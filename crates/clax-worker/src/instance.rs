//! [`InstanceDo`]: one Clax instance, the whole Clax server, in a Durable
//! Object.
//!
//! The object opens the instance's database in its own storage through the
//! `clax-do-vfs` VFS (`Store::open_on`, one connection, every store job
//! inline), keeps artifact content in git through the content store
//! `REPO_STORE` names (`crate::repos::worker::content_store`: versions in
//! `RepoDO`'s stand-in or Cloudflare Artifacts, assets in the `ASSETS`
//! bucket), made once per object and kept across the test route's
//! rebuilds, builds the server's state and router once
//! (`AppState::assemble`), and answers every request by calling the
//! router, its body read whole first (a body the router reads from the
//! runtime's stream would be read after the response was sent).
//!
//! # Roles
//!
//! The same server runs in two roles ([`Role`], [`Instance::build`]):
//! the instance's ([`InstanceDo`], everything below), and each clax's own
//! (`crate::clax::ClaxArtifactDo`), which serves its artifact's site host
//! over a copy of its rows in a database named by the object's ID. In the
//! artifact role the server runs no ClaxBot driver, no price catalog
//! refresh, no quickstart seeding, no session reaper or grant sweep, no planner refresh and prune, no git remotes and
//! none of the listeners beyond the stream hub's and the seats'
//! (`AppState::start_listeners`); its app data host is its object's own
//! documents (`crate::app_docs::ObjectHost`), in process, and refuses an
//! import (`clax_http::app_data_host::NoImport`), so only the instance
//! moves rows it holds, and keeps no audit copy of their changes
//! (`MovingAppData::without_audit`): it tells the instance of them, which
//! makes the copies; it reads its page views' open day as it is built and
//! hands their sums to the instance (`Analytics::handing_off`); it hands
//! the instance the site requests it cannot answer
//! (`AppState::instance_link`); and its alarm is set by
//! `AppState::next_sweep_in`, read from memory, and soon while something
//! waits for the instance, and runs `AppState::sweep` and that call alone
//! (`crate::clax`'s Calls to the instance). The instance's
//! `AppState::site_host` is `crate::clax::WorkerSites`, and after each
//! request, socket message, alarm and recorded push, before
//! its answer leaves, it sends the claxen what its changes made due
//! (`clax_http::site_host::SiteSync`), and each alarm sends the next
//! [`PASS_BATCH`] artifacts of the pass over every artifact
//! (`SiteSync::pass`); the alarm comes back soon while a send failed or a
//! pass runs. A clax's object that holds no copy builds no server (`crate::clax`). `GET /_internal/site-copies` at
//! `crate::INSTANCE_INTERNAL` answers where the copies stand
//! ([`Host::site_copies`]). With `CLAX_TEST_ROUTES` = `1` every answer
//! names the role that served it (`x-clax-served-by`) and the object
//! (`x-clax-object`).
//!
//! # Hosted mode
//!
//! With `HOSTED` = `1` the instance is a hosted Clax
//! (`clax_http::hosted`): people sign in through the browser (`/setup`
//! with the `SETUP_SECRET` secret, invites, sign-in links, guests), each
//! person's browser and agents act within their rights, and agent tokens
//! reach `/mcp`. Its public origin is `PUBLIC_ORIGIN` (required), each
//! artifact's site is served at `<artifact ID>.<SITE_DOMAIN>` (at
//! `<artifact ID>.localhost` without one; [`site_hosts`]),
//! `RETIRED_CONTENT_ORIGIN` (when set) is the retired content origin, where
//! an asset's old address only redirects to its artifact's site,
//! clients are named by `CF-Connecting-IP`, and a page view's country is
//! the `CF-IPCountry` the Worker sets from `request.cf.country` (the crate's
//! Site analytics). The owner's token
//! (`CLAX_TOKEN`, else one the object made and keeps) still works for the
//! CLI. Without `HOSTED`, no request reaches the object over a connection
//! of the owner's machine (`clax_http::auth::conn_of` is `None` on
//! wasm32), so it serves with the daemon's rules for a request from another
//! machine: the owner is whoever presents the bearer token, and every
//! browser is a viewer.
//!
//! # Sockets
//!
//! `GET /api/stream`, `GET /api/artifacts/<id>/live` (the live layers) and
//! `GET /api/artifacts/<id>/room` (the `room` capability) upgrade to
//! WebSockets the object accepts with the hibernation API: the router
//! admits the request and opens the stream, live socket or room socket
//! (`routes::stream::open_socket`, `routes::live_layers::live_socket`,
//! `routes::room::room_socket`), taking live seats through the server's
//! seat functions, and the object holds it beside the socket. A stream's
//! subscriptions stay on `POST /api/stream/<id>`, through the router and
//! its admission rules. The object drains every socket (a stream's frames,
//! one SSE block a text message; a live socket's batches; a room's frames)
//! after every request, socket message and alarm, and from a task the
//! hubs wake (`Hub::on_queue`, `LiveLayers::on_queue`) whenever they queue
//! frames, so what spawned listeners and timers dispatch goes out too. The
//! runtime answers the shell's `ping` on the stream with `pong` itself, so
//! an idle socket never wakes the object.
//!
//! Each socket's attachment keeps its kind, its key, the credentials it
//! was opened with (`SocketCredentials`: the viewer cookie's ULID, a tag of
//! the token when it was presented, a hosted session by its cookie's hash,
//! never a token or a cookie) and what reopens it (the stream's ID; the
//! artifact; a room socket's peer label and named rooms, and for one opened
//! on a site host its `SiteCredentials`: the pass it lives by, or the
//! visitor's ID; written again at the drain after that pass changes, its
//! renewal answered or a newer one presented on the site's
//! `/_clax/api/room/pass`, `RoomSocket::follow_pass`). An object rebuilt
//! after hibernation or eviction has empty hubs: at its first event it
//! reopens each socket as the same caller, checked against the store again
//! (a hosted session must still be live and still read the page; a site
//! holder's pass is decided by the clax's app object, a site visitor's
//! site still open to the world): a
//! stream gets a new stream and its `ready`, and the shell subscribes its
//! topics again; a live or room socket joins again and is sent its welcome
//! (and its rooms' peers).
//!
//! A site room socket whose pass's renewal goes unanswered is held (rule
//! 10, `clax_server::routes::room::held_after`, as the daemon's room loop
//! holds one): its rooms' frames wait in its receivers, what its page
//! sends waits in the object's storage (`room_held:<key>`, at most
//! [`MAX_STASH`] bytes), and its attachment says since when. It is
//! checked again at each event that asks (a change to its site's access)
//! and by the object's alarm, set every `ASK_AGAIN_S` while one is held:
//! it resumes, what waited handed over in order; or closes, what waited
//! forgotten; and held past `GIVE_UP_S` it closes 1013 `try again`. One
//! held when the object woke is not opened again until a check finds it
//! stays ([`Carried::Held`]).
//!
//! # Seats and presence across a wake
//!
//! The live seats held and the live presence reports are kept in the
//! object's storage after every event that changed them (a few hundred
//! bytes a seat or report), and taken back when the server is built: a
//! seated person stays seated, with their latest input, until their own
//! connection takes the seat again or it goes idle, so nobody who arrives
//! first after a wake takes it, and presence chips do not empty while tabs
//! report again.
//!
//! # App data
//!
//! Each clax's documents are in its own object (`crate::app_docs`): the
//! server's `AppState::app_data` is `MovingAppData` over
//! `crate::app_docs::AppDocs`, as the daemon's is over its files, so an
//! artifact's rows still in the instance's database move to its object at
//! its first call, and each call is carried to the object. Each alarm asks
//! the next [`PASS_BATCH`] claxen that have documents anywhere, which moves
//! those still in their old objects (`crate::app_data`) into their own,
//! until the pass reaches the last (`crate::app_docs::pass`, its place
//! kept in the object's storage). When an artifact is deleted
//! (`Event::ArtifactDeleted`) its object's storage is erased, its old
//! object's with it while its documents had not moved ([`erase_deleted`]).
//!
//! # Access
//!
//! Each clax's access record is its own shell object's (`crate::shell`):
//! the server's `AppState::access` is `MovingAccess` over
//! `crate::shell::WorkerAccess`, which moves a clax's record there at its
//! first change; each alarm moves the next [`PASS_BATCH`] claxen that have
//! not moved and erases the shell objects of deleted ones
//! (`clax_http::access_host::pass`), until a pass finds none owed.
//! `POST /_internal/clax-shell/record` at `crate::INSTANCE_INTERNAL` takes
//! a record a shell object sends from its alarm into the instance's rows,
//! and answers 404 for a clax that is gone, which the object erases itself
//! on. Each change holds the clax's lock (`AppState::access_changes`)
//! from its call to the shell object to the write of the answer, though
//! the object awaits between the two, so its changes are written in the
//! order the shell object answered them.
//! The notices owed to the shell objects (`clax_http::access_notices`) are
//! sent from the alarm, which every request sets for the next one due.
//! A session's first pass at a clax is recorded (rule 6) by the instance's
//! own pass routes (`clax_http::access_notices::pass_for_ticket`) before it
//! asks the clax's shell object for the pass, and, for a browser the shell
//! object's own server takes by its ticket (`clax_http::shell_gate`), at
//! `POST /_internal/clax-shell/first-pass`, which that server calls.
//!
//! # Threads
//!
//! Each clax's threads move to its shell object too (`crate::shell`'s The
//! clax's threads): the server's `AppState::threads` is `MovingThreads`
//! over `crate::shell::WorkerThreads`, which moves a clax's threads at its
//! first thread request, and an alarm runs the pass
//! (`clax_http::thread_host::pass`) whenever the store lists something it
//! owes (`clax_http::thread_host::next_pass`): it finishes the next
//! [`PASS_BATCH`] moves that stopped, hands the next [`PASS_BATCH`] moved
//! claxen the operations the instance queued for them, and moves the next
//! [`PASS_BATCH`]; the alarm is set again at once while anything is owed,
//! or `clax_http::thread_host::PASS_RETRY` after a pass in which every
//! one failed. While `clax_store::thread_rows::UNMOVED` lists anything,
//! the pass moves no clax's threads (it lists nothing). `POST /_internal/clax-shell/threads-move`
//! moves one clax's threads at its shell object's ask.
//!
//! # Pushes
//!
//! `POST /_internal/pushed` at the host `crate::INSTANCE_INTERNAL`
//! (`{"artifact", "person", "session"}`; see the crate's Pushes) records
//! the artifact's pushed commits as versions published by that person and
//! session (`clax_http::pushes::reconcile`), answering `{"recorded":
//! [n, …]}`; streams hear of each as of a publish. A missing or deleted
//! artifact records nothing (200); a failure is 503.
//!
//! `POST /_internal/reach` there (`{"artifact"}`) answers 204 when the
//! artifact lies within the owner's reach (`clax_store::Store::reach`: the
//! owner made it), else 404: what the Worker's diagnostics ask before they
//! read or hand out an artifact's repository.
//!
//! # Alarm
//!
//! The daemon's loops run from the object's alarm instead, set for when
//! the earliest of them next has something to do: `AppState::sweep` by
//! `AppState::next_sweep_in` (a working record or presence report lapsing,
//! a gone viewer dropping, a draft going idle, a detached stream's grace
//! ending, a live seat going idle, a question's grace ending: graces run
//! on no timer here, `questions::SweptGraces`; on a hosted instance, the
//! batch of page views a minute old and the UTC day's rollover,
//! `clax_http::analytics`), the grant expiry by
//! `Store::grants_next_due`, a queue lease's lapse, which the sweep
//! announces, by `Store::next_lease_lapse`, and the store's planner refresh an hour after
//! the last one once a request that may write was served, with the prune
//! of ended ClaxBot runs and of site analytics' daily totals past their
//! 13 months ([`prune_pass`]). A server built anew reads whether a day of
//! page views is still open at its first event, so a wake sets no alarm
//! for that read alone; the views not yet written when the object is
//! evicted are lost (at most a minute of them). An alarm that
//! fires for any of them also refreshes the price catalog once its cache
//! is a day old (`clax_server::catalog::refresh_if_stale`, tried at most
//! once an hour, within 45 s), last, after ClaxBot's drive and the next
//! alarm set; none is set for the catalog alone. After every
//! request, socket event and alarm the object works that time out again and
//! moves the alarm earlier when it must; with nothing due it holds no
//! alarm, so an idle object, open sockets or not, sleeps until a request or
//! a message wakes it. An alarm is never set sooner than `SWEEP_INTERVAL`
//! ahead, the daemon's own sweep period. A server built anew starts a grace
//! for each open hook question no poll holds (its poll did not outlive the
//! old one).
//!
//! # ClaxBot
//!
//! The server's ClaxBot driver (`crate::bot`) is made with it, its routes'
//! wakes queued for the object. A run started or cancelled wants the alarm
//! at once (not [`MIN_ALARM_MS`] ahead); the alarm then drives the runs for
//! its budget (`crate::bot::alarm_budget`), working the timed work above as
//! it falls due meanwhile (no other alarm runs before this one ends) and
//! keeping the alarm `crate::bot::RESUME_AFTER` ahead, and is set
//! afterwards for the earliest of the driver's next wake and that work. A
//! run's events (`GET /api/bot/runs/<id>/events`) stream as the router's
//! SSE response from the object: an open stream holds the object awake,
//! and lasts no longer than its run; after an eviction the reader
//! reconnects with its `Last-Event-ID` and the new server replays the
//! committed steps.

use clax_http::state::InstanceFeedback;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::sync::Arc;

use clax_core::Home;
use clax_core::content::ContentStore;
use clax_http::host::SiteHosts;
use clax_http::identity::SocketCredentials;
use clax_http::site_access::SiteCredentials;
use clax_http::state::AppState;
use clax_realtime::stream::Conn;
use clax_server::routes::live_layers::{LiveOpened, LiveSocket, LiveStep};
use clax_server::routes::room::{self, RoomCheck, RoomOpened, RoomSocket, RoomStep, Standing};
use clax_server::routes::stream::{CLAX_STREAM_KEY, SocketStream, open_stream_with};
use clax_store::Store;
use serde::{Deserialize, Serialize};
use tower_service::Service;
use wasm_bindgen::JsValue;
use worker::{
    DurableObject, Env, Request, Response, Result, State, WebSocket, WebSocketIncomingMessage,
    WebSocketPair, durable_object,
};

use crate::store::{DoPageStore, run};

/// The instance's content store (see the module docs).
#[cfg(target_arch = "wasm32")]
pub(crate) fn content_store(env: &Env) -> Result<Arc<dyn ContentStore>> {
    crate::repos::worker::content_store(env)
}

/// The content store's bindings exist only in a Worker.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn content_store(_env: &Env) -> Result<Arc<dyn ContentStore>> {
    Err(worker::Error::RustError(
        "an instance's content store is a Worker's (wasm32)".into(),
    ))
}

/// Installs the server's git remotes (`crate::repos::worker::git_remotes`):
/// its git token routes mint from `RepoDO`'s ledger. Without the `REPO`
/// binding they answer `not_available`, as on the daemon.
#[cfg(target_arch = "wasm32")]
fn install_git_remotes(app: &AppState, env: &Env) {
    match crate::repos::worker::git_remotes(env) {
        Ok(r) => app.git_remotes.set(r),
        Err(e) => worker::console_error!("the git remotes are off: {e}"),
    }
}

/// The repositories' bindings exist only in a Worker.
#[cfg(not(target_arch = "wasm32"))]
fn install_git_remotes(_app: &AppState, _env: &Env) {}

/// The database file's name in the object's storage.
const DB_FILE: &str = "clax.db";
/// The soonest an alarm is set for, from now: the daemon's sweep period.
const MIN_ALARM_MS: f64 = clax_realtime::working::SWEEP_INTERVAL.as_millis() as f64;
/// How long after the last planner refresh the next is due, once a request
/// that may write was served.
const OPTIMIZE_MS: f64 = clax_store::OPTIMIZE_INTERVAL.as_millis() as f64;
/// How long after one try of a price catalog refresh the alarm tries
/// again, while the cache is stale.
const CATALOG_RETRY_MS: f64 = 3_600_000.0;
/// The longest an alarm spends on a price catalog refresh.
const CATALOG_DEADLINE: std::time::Duration = std::time::Duration::from_secs(45);
/// The most bytes of one room socket message (as the daemon's room route).
const MAX_ROOM_MESSAGE: usize = 64 * 1024;
/// The most artifacts one alarm sends their copies in the pass over every
/// artifact (`clax_http::site_host::SiteSync::pass`): each is a read of
/// its rows and one call to its object.
const PASS_BATCH: usize = 25;
/// [`PASS_BATCH`], or with the test routes on, `CLAX_TEST_PASS_BATCH`
/// when it is a number (`0` holds the pass where it is).
fn pass_batch(env: &Env) -> usize {
    if var(env, "CLAX_TEST_ROUTES") != "1" {
        return PASS_BATCH;
    }
    var(env, "CLAX_TEST_PASS_BATCH")
        .parse()
        .unwrap_or(PASS_BATCH)
}

/// The test route that counts the object's requests (see
/// [`Host::test_route`]), itself not counted.
pub(crate) const REQUESTS_PATH: &str = "/_worker/requests";

/// How many of its latest requests the object names at
/// [`REQUESTS_PATH`] (`seen`).
const SEEN_KEPT: usize = 64;

/// What a socket carries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    /// `/api/stream` (attachments written before kinds name none).
    #[default]
    Stream,
    /// `/api/artifacts/<id>/live`.
    Live,
    /// `/api/artifacts/<id>/room`.
    Room,
}

/// What a socket's attachment carries across hibernation (well under the
/// platform's 2,048 bytes: two hex IDs, a ULID, a 16-digit tag, a 64-digit
/// hash, an artifact ID, a peer label, at most a few room names and, for a
/// room socket opened on a site host, a site session's 64-digit hash or a
/// visitor ID).
#[derive(Serialize, Deserialize)]
struct Attachment {
    #[serde(default, skip_serializing_if = "is_stream")]
    kind: Kind,
    sock: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    stream: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    aid: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    peer: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    rooms: Vec<String>,
    /// What a room socket opened on a site host was let in by
    /// ([`RoomSocket::site`]), which its caller is found again by.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    site: Option<SiteCredentials>,
    /// Since when (the server's clock, Unix seconds) a site room socket is
    /// held for its pass's renewal (rule 10): what the page sent meanwhile
    /// waits in the object's storage ([`stash_key`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    held: Option<i64>,
    /// On a clax's shell object, the pass its session was let in by
    /// (`clax_http::shell_gate`, at most 394 characters), which the
    /// server keeps again when the socket is reopened, so a later access
    /// change renews it rather than ending the session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pass: Option<String>,
    /// Whether a stream's `ready` named each clax's own stream
    /// (`clax_server::routes::stream::open_stream_with`'s `announce`: a
    /// browser session's `/api/stream` on the instance), which its
    /// reopening after a wake names again: a `ready` without it would send
    /// the clax's topics, its live seats among them, back to the instance.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    announce: bool,
    #[serde(flatten)]
    creds: SocketCredentials,
}

fn is_stream(k: &Kind) -> bool {
    *k == Kind::Stream
}

/// What a socket carries, live.
enum Carried {
    Stream(Box<Conn>),
    Live(Box<LiveSocket>),
    Room(Box<RoomSocket>),
    /// A site room socket found held (its attachment's `held`) when the
    /// object woke: not opened again until a check finds it stays.
    Held(Box<HeldRoom>),
}

/// A site room socket held for its pass's renewal across a wake
/// ([`Carried::Held`]): what it is checked by, since when it is held, and
/// its registration with the clax's app object, which holds the pass it
/// lives by once its renewal is answered.
struct HeldRoom {
    check: RoomCheck,
    since: Option<i64>,
    hold: Option<clax_http::app_access::SocketHold>,
}

/// The storage key of what the page of held socket `sock` sent while it
/// was held, in order (JSON, a list of text messages).
fn stash_key(sock: &str) -> String {
    format!("room_held:{sock}")
}

/// The most a held socket's page may send while it is held (bytes, all
/// messages together): past it the socket closes [`room::GIVE_UP`], as
/// one held too long does, and its page connects again.
const MAX_STASH: usize = 1024 * 1024;

/// A socket and what it carries.
struct Socket {
    ws: WebSocket,
    carried: Carried,
}

/// The server: built once per object, rebuilt only by the test route.
pub(crate) struct Instance {
    pub(crate) app: AppState,
    pub(crate) router: axum::Router,
    sockets: RefCell<HashMap<String, Socket>>,
    /// The object's storage, where held sockets' messages wait
    /// ([`stash_key`]).
    sql: worker::SqlStorage,
    /// The seats and presence last written to storage, as written.
    kept: RefCell<String>,
    /// Whether the open hook questions' graces were started.
    graced: Cell<bool>,
    /// Whether the page views' open day was read (`InstanceDo::revive`).
    analytics_read: Cell<bool>,
    /// ClaxBot's driver (`crate::bot`); none in the artifact role.
    bot: Option<crate::bot::WorkerBot>,
    /// In the artifact role, its artifact's document changes heard on its own
    /// bus, which the instance is told of (`crate::clax`).
    pub(crate) heard: Option<clax_http::clax_link::DocsHeard>,
    /// In the shell role, its place in the instance's sequence of its
    /// clax's events (`crate::clax`'s relay): a server built anew starts
    /// with none, and its first batch then resyncs its streams.
    pub(crate) relayed: RefCell<clax_realtime::relay::RelayOrder>,
    /// What keeps the claxen's own servers in step
    /// (`clax_http::site_host::SiteSync`): in the instance role alone.
    pub(crate) sync: Option<clax_http::site_host::SiteSync>,
    /// The pass moving each clax's access record to its shell object
    /// (`clax_http::access_host::pass`) found nothing owed, or every one
    /// it tried failed, since this server was built: the alarm runs it no
    /// more until the next.
    access_passed: Cell<bool>,
    /// The pass moving each clax's documents into its object
    /// (`crate::app_docs::pass`) is done, as the instance's storage keeps
    /// it, or stalled on a failure since this server was built: the alarm
    /// runs it no more until the next.
    docs_passed: Cell<bool>,
    /// ClaxBot's web source, when the Worker has one
    /// ([`AdminWebView`], [`Instance::start_wanted_web_check`]).
    web: Option<Arc<dyn clax_bot::WebSource>>,
    /// ClaxBot's scripted web source in the test mode (`CLAX_TEST_ROUTES`
    /// and `CLAX_TEST_WEB` both `1`), which `POST /_worker/web-fixtures`
    /// loads; `None` otherwise.
    test_web: Option<Arc<crate::web_source::FixtureWeb>>,
    /// Kept so the streams' `shutdown` never closes.
    _shutdown: tokio::sync::watch::Sender<bool>,
    /// Dropped last: keeps the database file in the VFS.
    _db: clax_do_vfs::Registered,
}

/// Which server an object runs (see the module docs' Roles).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    /// The instance: the whole server, the system of record.
    Instance,
    /// A clax's own: its site host alone, over a copy of its rows.
    Artifact,
    /// A clax's shell object's (`crate::shell::ClaxShellDo`): the app
    /// host's requests a browser makes of its clax by a ticket
    /// (`clax_http::shell_gate`), over a copy of its rows of its own.
    Shell,
}

impl Role {
    /// The role's name, as the test mode's `x-clax-served-by` header says it.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Role::Instance => "instance",
            Role::Artifact => "artifact",
            Role::Shell => "shell",
        }
    }

    /// Whether the role is a clax's own server, over a copy of its rows
    /// (the artifact's or the shell's).
    pub(crate) fn of_a_clax(self) -> bool {
        matches!(self, Role::Artifact | Role::Shell)
    }
}

/// One Clax instance (see the module docs).
#[durable_object]
pub struct InstanceDo {
    host: Host,
}

/// What an object that runs the server holds, in either role.
pub(crate) struct Host {
    pub(crate) role: Role,
    pub(crate) state: State,
    pub(crate) env: Env,
    /// The content store, made once per object.
    pub(crate) content: std::result::Result<Arc<dyn ContentStore>, String>,
    pub(crate) inner: RefCell<std::result::Result<Rc<Instance>, String>>,
    /// Whether the sockets the object found at its start were reopened.
    pub(crate) revived: Cell<bool>,
    /// The alarm's time (ms) as this object last read or set it: `None`
    /// before it has been read, `Some(None)` with none set.
    pub(crate) alarm: Rc<Cell<Option<Option<f64>>>>,
    /// Whether a request that may write was served since the last planner
    /// refresh.
    wrote: Cell<bool>,
    last_optimize: Cell<f64>,
    /// Whether the last prune of ended ClaxBot runs left more: the next
    /// alarm, [`MIN_ALARM_MS`] away, prunes again ([`prune_wanted`]).
    prune_more: Cell<bool>,
    /// When the alarm last tried a price catalog refresh (ms), so a
    /// catalog that cannot be read is tried at most once in
    /// [`CATALOG_RETRY_MS`].
    last_catalog_try: Cell<f64>,
    /// The request bodies the object holds.
    pub(crate) bodies: BodyBudget,
    /// In the artifact role, the artifact whose copy the object holds (kept in
    /// its storage at the first copy), `None` before one.
    pub(crate) artifact: RefCell<Option<String>>,
    /// In the artifact role, whether its storage was erased (its artifact was
    /// deleted), as kept there (`crate::clax::ERASED_KEY`).
    pub(crate) erased: Cell<bool>,
    /// The requests this object took since it was made, the test route's
    /// own aside (`GET /_worker/requests`).
    served: Cell<u64>,
    /// With the test routes on, what each of those requests was (`<method>
    /// <host><path>`), the latest [`SEEN_KEPT`]: the test route's aside.
    seen: RefCell<std::collections::VecDeque<String>>,
    /// In the instance role, the calls the claxen's own servers made of
    /// it since it was made, by kind (`crate::clax`): site requests handed
    /// over, document changes told, view batches handed over, copies
    /// asked for, app host room callers decided (and decided again),
    /// hosted sessions checked again, records moved, live drafts asked
    /// for, and people's engagement told.
    pub(crate) from_claxen: Cell<[u64; 9]>,
    /// In the instance role, the times the Worker asked where the claxen's
    /// copies stand ([`WORKER_FACTS_PATH`]) since it was made.
    pub(crate) asked: Cell<u64>,
    /// In the artifact role with no copy, the one call for it to the
    /// instance in flight, which every request meanwhile awaits
    /// (`crate::clax`).
    pub(crate) pulling: RefCell<Option<crate::clax::Pulling>>,
    /// In the artifact role, whether the instance answered that it holds
    /// no such artifact: kept in memory alone, for the object's life.
    pub(crate) refused: Cell<bool>,
    /// In the artifact role, whether every artifact has its copy, as the
    /// instance's answer or the Worker said: kept in memory alone.
    pub(crate) sync_complete: Cell<bool>,
    /// In the artifact role, the server over an empty database in memory
    /// that answers when the object holds no copy
    /// ([`Instance::build_absent`]), made at its first use.
    pub(crate) absent: RefCell<Option<Rc<Instance>>>,
    /// In the artifact role, what is to be sent to the instance and is not
    /// yet (`crate::clax`), read from its storage at its first use.
    pub(crate) outbox: Rc<clax_http::clax_link::Outbox>,
    /// In the artifact role, its app object (`crate::clax`), woken from its
    /// storage at its first use: the one its server decides its site by.
    pub(crate) apps: Arc<clax_http::app_access::AppSites>,
    /// In the artifact role, its clax's documents (`crate::app_docs`),
    /// which its server and the instance's calls both reach.
    pub(crate) docs: Option<Rc<crate::app_docs::ObjectDocs>>,
}

/// How long `GET /api/admin/web` waits for the web source's check
/// ([`AdminWebView`]) before it answers "checking".
const ADMIN_WEB_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// The admin's view of the web settings checks the Worker's web source
/// (`clax_http::bot::AdminWebCheck`, run by `GET /api/admin/web` once the
/// caller is known to be an admin): it starts the source's check if one
/// is due, whether web use is on or not, so the admin learns before
/// turning it on, and waits for it at most [`ADMIN_WEB_WAIT`]; the view
/// answers `checking` if it has not finished. No other request waits: a
/// decision on web use asks for a check, which starts after the request
/// ([`Instance::start_wanted_web_check`]). The source is held in a
/// `SendWrapper`, as the Worker's other JavaScript-backed values are: a
/// Durable Object runs on one thread.
struct AdminWebView(worker::send::SendWrapper<Arc<dyn clax_bot::WebSource>>);

impl clax_http::bot::AdminWebCheck for AdminWebView {
    fn before_view(&self) -> futures_util::future::BoxFuture<'static, ()> {
        let web = self.0.0.clone();
        Box::pin(worker::send::SendFuture::new(async move {
            web.start_check();
            web.wait_check(ADMIN_WEB_WAIT).await;
        }))
    }
}

pub(crate) fn var(env: &Env, name: &str) -> String {
    env.var(name).map(|v| v.to_string()).unwrap_or_default()
}

/// A secret, else a var of the name (`wrangler dev --var`), else empty.
fn secret(env: &Env, name: &str) -> String {
    env.secret(name)
        .map(|v| v.to_string())
        .unwrap_or_else(|_| var(env, name))
}

/// Sets the object's alarm [`MIN_ALARM_MS`] from now unless one is set
/// sooner: for work left due outside a request's own schedule (the flush
/// a clax's call runs after its answer, `crate::clax`). `cached` is the
/// host's record of its alarm ([`Host::schedule`]'s), kept in step.
pub(crate) async fn alarm_soon(storage: &worker::Storage, cached: &Cell<Option<Option<f64>>>) {
    let now = now_ms();
    if let Ok(Some(at)) = storage.get_alarm().await
        && (at as f64) <= now + MIN_ALARM_MS
    {
        cached.set(Some(Some(at as f64)));
        return;
    }
    let delay = std::time::Duration::from_millis(MIN_ALARM_MS as u64);
    match storage.set_alarm(delay).await {
        Ok(()) => cached.set(Some(Some(now + MIN_ALARM_MS))),
        Err(e) => {
            // Unknown: the next schedule reads it.
            cached.set(None);
            worker::console_warn!("the alarm for what is left due was not set: {e}");
        }
    }
}

fn now_ms() -> f64 {
    js_sys::Date::now()
}

/// Sets `state`'s alarm `wait` from now, at least [`MIN_ALARM_MS`], unless
/// one is set sooner; `known` ([`Host::alarm_known`]) is then unknown, so
/// the next [`Host::schedule`] reads it again.
pub(crate) async fn alarm_within(
    state: &State,
    wait: std::time::Duration,
    known: &Cell<Option<Option<f64>>>,
) {
    let storage = state.storage();
    let wait = (wait.as_millis() as f64).max(MIN_ALARM_MS);
    let at = now_ms() + wait;
    let sooner = matches!(storage.get_alarm().await, Ok(Some(set)) if (set as f64) <= at);
    if !sooner
        && storage
            .set_alarm(std::time::Duration::from_millis(wait as u64))
            .await
            .is_err()
    {
        worker::console_warn!("a clax's alarm was not set for what waits for the instance");
    }
    known.set(None);
}

/// `bytes` random bytes from the platform's cryptographic source
/// (`crypto.getRandomValues`), in hex.
pub(crate) fn random_hex(bytes: usize) -> Result<String> {
    let mut b = vec![0u8; bytes];
    getrandom::fill(&mut b).map_err(rust_err)?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

/// The key [`crate::clax::STATE_KEY_KEY`] keeps, from its 64 hex digits.
fn state_key_of(hex: &str) -> Result<[u8; 32]> {
    let bad = || rust_err("a clax's object keeps a state key of no key's form");
    if hex.len() != 64 || !hex.is_ascii() {
        return Err(bad());
    }
    let mut out = [0u8; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).map_err(|_| bad())?;
    }
    Ok(out)
}

fn rust_err(e: impl std::fmt::Display) -> worker::Error {
    worker::Error::RustError(e.to_string())
}

/// What reaches an object's SQL storage: its `State`, or the storage.
pub(crate) trait Stored {
    fn stored_sql(&self) -> worker::SqlStorage;
}

impl Stored for State {
    fn stored_sql(&self) -> worker::SqlStorage {
        self.storage().sql()
    }
}

impl Stored for worker::SqlStorage {
    fn stored_sql(&self) -> worker::SqlStorage {
        self.clone()
    }
}

/// The object's own key-value rows (`_clax_instance`).
fn kv_table(state: &impl Stored) -> Result<worker::SqlStorage> {
    let sql = state.stored_sql();
    run(
        &sql,
        "CREATE TABLE IF NOT EXISTS _clax_instance (key TEXT PRIMARY KEY, value TEXT NOT NULL)",
        vec![],
    )?;
    Ok(sql)
}

pub(crate) fn kv_get(state: &impl Stored, key: &str) -> Result<Option<String>> {
    let sql = kv_table(state)?;
    let row = sql
        .exec_raw(
            "SELECT value FROM _clax_instance WHERE key = ?",
            vec![JsValue::from(key)],
        )?
        .raw()
        .next()
        .transpose()?;
    Ok(match row.as_deref() {
        Some([worker::SqlStorageValue::String(t)]) => Some(t.clone()),
        _ => None,
    })
}

/// [`kv_get`] that writes nothing: `None` while the table does not exist
/// (a clax's object that never took a copy holds none).
pub(crate) fn kv_peek(state: &impl Stored, key: &str) -> Result<Option<String>> {
    let sql = state.stored_sql();
    let held = sql
        .exec_raw(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = '_clax_instance'",
            vec![],
        )?
        .raw()
        .next()
        .transpose()?
        .is_some();
    if !held {
        return Ok(None);
    }
    kv_get(state, key)
}

/// The address of a clax's own stream, which a browser session's
/// `/api/stream` names in its `ready`
/// (`clax_http::state::AppState::clax_stream`).
const CLAX_STREAM: &str = "/api/artifacts/{id}/stream";

/// The instance's relay numbering of each clax
/// (`clax_http::site_host::RelayMarks`), in its own key-value rows (one
/// row per clax, `relay:<artifact ID>` = `<epoch> <next>`), so a server
/// built anew after a wake goes on with it.
struct KvRelayMarks(worker::send::SendWrapper<worker::SqlStorage>);

impl KvRelayMarks {
    fn key(aid: &str) -> String {
        format!("relay:{aid}")
    }
}

impl clax_http::site_host::RelayMarks for KvRelayMarks {
    fn load(&self, aid: &str) -> Option<(String, u64)> {
        let v = kv_get(&self.0.0, &Self::key(aid)).ok().flatten()?;
        let (epoch, next) = v.split_once(' ')?;
        Some((epoch.to_string(), next.parse().ok()?))
    }

    fn keep(&self, aid: &str, epoch: &str, next: u64) {
        if let Err(e) = kv_put(&self.0.0, &Self::key(aid), &format!("{epoch} {next}")) {
            worker::console_warn!("{aid}'s relay numbering was not kept: {e}");
        }
    }

    fn forget(&self, aid: &str) {
        if let Err(e) = kv_delete(&self.0.0, &Self::key(aid)) {
            worker::console_warn!("{aid}'s relay numbering was not forgotten: {e}");
        }
    }
}

pub(crate) fn kv_delete(state: &impl Stored, key: &str) -> Result<()> {
    let sql = kv_table(state)?;
    run(
        &sql,
        "DELETE FROM _clax_instance WHERE key = ?",
        vec![JsValue::from(key)],
    )
}

pub(crate) fn kv_put(state: &impl Stored, key: &str, value: &str) -> Result<()> {
    let sql = kv_table(state)?;
    run(
        &sql,
        "INSERT INTO _clax_instance (key, value) VALUES (?, ?)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        vec![JsValue::from(key), JsValue::from(value)],
    )
}

/// The commit the Worker was built from when its build named one:
/// `CLAX_BUILD_COMMIT` in the build's environment, else `unknown`
/// ([`build_commit`]).
const BUILD_COMMIT: &str = match option_env!("CLAX_BUILD_COMMIT") {
    Some(c) if !c.is_empty() => c,
    _ => "unknown",
};

/// The commit `/healthz` reports: the `CLAX_BUILD_COMMIT` var when set
/// (deploy.mjs sets it to the commit it deployed), else [`BUILD_COMMIT`];
/// `unknown` is reported as `null`. Bazel builds name no commit
/// (docs/bazel.md, "Differences from Cargo"), so a deploy names it.
fn build_commit(var: &str) -> &'static str {
    static FROM_VAR: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    if var.is_empty() {
        BUILD_COMMIT
    } else {
        FROM_VAR.get_or_init(|| var.to_owned())
    }
}

/// The fewest characters a set `CLAX_TOKEN` may have: the owner's
/// credential of a public Worker must not be guessable (the one the object
/// makes is 64 hex digits).
const MIN_TOKEN_CHARS: usize = 32;

/// `set`, a `CLAX_TOKEN`, when it is long enough to be the owner's token;
/// otherwise why not.
fn checked_token(set: &str) -> std::result::Result<(), String> {
    if set.chars().count() < MIN_TOKEN_CHARS {
        return Err(format!(
            "CLAX_TOKEN must be at least {MIN_TOKEN_CHARS} characters (it has {}); \
             set a random one, or unset it and the instance makes its own",
            set.chars().count()
        ));
    }
    Ok(())
}

/// The owner's token: `CLAX_TOKEN` when set (refused when shorter than
/// [`MIN_TOKEN_CHARS`]), else the one the object keeps in its storage, made
/// on first use.
fn owner_token(state: &State, env: &Env) -> Result<String> {
    let set = secret(env, "CLAX_TOKEN");
    if !set.is_empty() {
        checked_token(&set).map_err(worker::Error::RustError)?;
        return Ok(set);
    }
    if let Some(t) = kv_get(state, "token")? {
        return Ok(t);
    }
    let token = random_hex(32)?;
    kv_put(state, "token", &token)?;
    Ok(token)
}

/// Hosted mode as the Worker's vars and secrets set it (see the module
/// docs): `None` without `HOSTED` = `1`; an error for a hosted instance
/// whose origins hosted mode does not take.
fn hosted(env: &Env) -> Result<Option<Arc<clax_http::hosted::Hosted>>> {
    if var(env, "HOSTED") != "1" {
        return Ok(None);
    }
    let public = var(env, "PUBLIC_ORIGIN");
    let setup = secret(env, "SETUP_SECRET");
    let h = clax_http::hosted::Hosted::new(&public, Some(setup.as_str()))
        .ok_or_else(|| {
            rust_err(format!(
                "HOSTED is 1 and PUBLIC_ORIGIN must be an https:// origin (http:// on localhost), not {public:?}"
            ))
        })?
        .behind_cloudflare(true);
    let h = h.with_sites(site_hosts(env).map_err(rust_err)?);
    let retired = var(env, "RETIRED_CONTENT_ORIGIN");
    let h = if retired.is_empty() {
        h
    } else {
        h.with_retired_content_origin(&retired).ok_or_else(|| {
            rust_err(format!(
                "RETIRED_CONTENT_ORIGIN must be an origin of its own host, not {retired:?}"
            ))
        })?
    };
    // GitHub sign-in: on with `GITHUB_CLIENT_ID` and the secret
    // `GITHUB_CLIENT_SECRET`; `OWNER_GITHUB` names the owner's login;
    // `GITHUB_OAUTH_BASE` and `GITHUB_API_BASE` point a test at a fake.
    let opt = |name: &str| Some(var(env, name)).filter(|v| !v.is_empty());
    let github = clax_http::github::GitHub::new(
        &var(env, "GITHUB_CLIENT_ID"),
        &secret(env, "GITHUB_CLIENT_SECRET"),
        opt("OWNER_GITHUB").as_deref(),
        opt("GITHUB_OAUTH_BASE").as_deref(),
        opt("GITHUB_API_BASE").as_deref(),
    );
    let max_artifacts = opt("MEMBER_MAX_ARTIFACTS")
        .and_then(|v| v.parse().ok())
        .unwrap_or(clax_store::github::DEFAULT_MAX_ARTIFACTS);
    // The public gallery that signed-out visitors see: on only with
    // `PUBLIC_GALLERY=1`.
    let public_gallery = opt("PUBLIC_GALLERY").is_some_and(|v| v == "1");
    // The Terms of Service and Privacy Policy: `LEGAL=bundled` for the
    // documents in docs/legal, or `TERMS_URL`, `PRIVACY_URL` and
    // `LEGAL_VERSION` for the deployment's own; none shows none.
    let legal = clax_core::config::Legal::from_settings(
        opt("LEGAL").as_deref(),
        opt("TERMS_URL").as_deref(),
        opt("PRIVACY_URL").as_deref(),
        opt("LEGAL_VERSION").as_deref(),
    )
    .map_err(rust_err)?;
    // The landing page's reel, served from elsewhere: `REEL_URL` (the
    // video) and `REEL_POSTER_URL` (its poster frame); none serves only
    // what the quickstart release carries.
    let reel = opt("REEL_URL")
        .map(|v| clax_http::hosted::Reel::new(&v, opt("REEL_POSTER_URL").as_deref()))
        .transpose()
        .map_err(rust_err)?;
    let h = h
        .with_github(github, max_artifacts)
        .with_public_gallery(public_gallery)
        .with_legal(legal)
        .with_name(opt("INSTANCE_NAME"))
        .with_reel(reel);
    Ok(Some(Arc::new(h)))
}

/// The site hosts of a hosted instance (see the module docs): under
/// `SITE_DOMAIN`, else `None` (`<artifact ID>.localhost`, as without
/// `HOSTED`). The Worker classifies every request by them before any route
/// (`crate::fetch`), and the instance's hosted mode serves sites under them.
pub(crate) fn site_hosts(env: &Env) -> std::result::Result<Option<SiteHosts>, String> {
    sites_of(
        var(env, "HOSTED") == "1",
        &var(env, "SITE_DOMAIN"),
        &var(env, "PUBLIC_ORIGIN"),
    )
}

/// [`site_hosts`] from the vars' values: an empty `domain`, or any when not
/// `hosted`, is `None`; `domain` must be a bare domain name that is neither
/// `public`'s host nor a domain above or under it, the rule
/// `[hosted] site_domain` follows (`clax_core::config::hosted_site_domain`).
fn sites_of(
    hosted: bool,
    domain: &str,
    public: &str,
) -> std::result::Result<Option<SiteHosts>, String> {
    use clax_core::config::{SiteDomainError, hosted_site_domain};
    if !hosted || domain.is_empty() {
        return Ok(None);
    }
    let domain = hosted_site_domain(domain, public).map_err(|e| match e {
        SiteDomainError::NotBare => {
            format!("SITE_DOMAIN must be a bare domain name such as clax.run, not {domain:?}")
        }
        SiteDomainError::SharesPublicHost {
            domain,
            public_host,
        } => format!(
            "SITE_DOMAIN {domain:?} must not be PUBLIC_ORIGIN's host {public_host}, a domain above it or one under it"
        ),
    })?;
    SiteHosts::new(&domain)
        .map(Some)
        .ok_or_else(|| format!("SITE_DOMAIN {domain:?} is not a site domain"))
}

/// The instance's own feedback integration
/// (`clax_server::integrations::feedback`): the queue `CLAX_FEEDBACK_QUEUE`
/// names and the service grant in `CLAX_FEEDBACK_SERVICE_GRANT` (JSON
/// `{token, private_key}`), minting for the hosted public origin.
/// Each is read as a secret, else a var of the name (a deploy rewrites the
/// Worker's vars from its config, and keeps its secrets). With neither,
/// it is the instance's own ([`InstanceFeedback::Own`]: a hosted instance
/// makes its queue and grant itself, on the daemon's code path); with one
/// alone, on an instance that is not hosted, or with a grant that does not
/// check, it is off (logged when given), and the instance serves on.
fn feedback_of(env: &Env, app: &AppState) -> InstanceFeedback {
    let queue = secret(env, "CLAX_FEEDBACK_QUEUE");
    let grant = secret(env, "CLAX_FEEDBACK_SERVICE_GRANT");
    let (queue_set, grant_set) = (!queue.trim().is_empty(), !grant.trim().is_empty());
    if !queue_set && !grant_set {
        return InstanceFeedback::Own;
    }
    let Some(origin) = app.hosted.as_ref().map(|h| h.origin.clone()) else {
        return InstanceFeedback::Off;
    };
    if !queue_set || !grant_set {
        worker::console_error!(
            "CLAX_FEEDBACK_QUEUE and CLAX_FEEDBACK_SERVICE_GRANT are set together or not at all; the feedback integration is off"
        );
        return InstanceFeedback::Off;
    }
    match clax_server::integrations::feedback::integration(&queue, &origin, &origin, &grant) {
        Ok(i) => InstanceFeedback::Configured(Arc::new(i)),
        Err(e) => {
            let name = match e.input {
                clax_server::integrations::feedback::Input::Queue => "CLAX_FEEDBACK_QUEUE",
                clax_server::integrations::feedback::Input::Grant => "CLAX_FEEDBACK_SERVICE_GRANT",
            };
            worker::console_error!("{name}: {e}; the feedback integration is off");
            InstanceFeedback::Off
        }
    }
}

/// What the instance says about the Clax app: its app links
/// (`APPLE_TEAM_ID`; `ANDROID_PACKAGE` with `ANDROID_SHA256`) and store
/// pages (`IOS_STORE_URL`, `ANDROID_STORE_URL`); none without them, and
/// an error for a value [`clax_core::config::ClaxApp::from_settings`]
/// refuses.
fn clax_app(env: &Env) -> Result<clax_core::config::ClaxApp> {
    let opt = |name: &str| Some(var(env, name)).filter(|v| !v.is_empty());
    clax_core::config::ClaxApp::from_settings(
        opt("APPLE_TEAM_ID").as_deref(),
        opt("ANDROID_PACKAGE").as_deref(),
        opt("ANDROID_SHA256").as_deref(),
        opt("IOS_STORE_URL").as_deref(),
        opt("ANDROID_STORE_URL").as_deref(),
    )
    .map_err(rust_err)
}

/// ClaxBot's state for the routes and its driver (`crate::bot`), as the
/// daemon's `clax_server::bot::driver` makes them: the key-encryption key
/// from the `CLAX_KEK` secret alone (never a plain var; unset or not a
/// key: no key is stored or opened, the key routes answer 503 `no_kek`
/// and a send to ClaxBot is refused `not_configured`), no configured
/// overrides and no environment key; the Worker Loader sandbox, made
/// first (when it cannot be, ClaxBot is off: `enabled` is false and a send
/// is refused `not_configured`); the server's host; and a driver of its
/// own ID, installed as the routes' run seam; and its web source
/// (`crate::bot::web_source`: `test_web` in the test mode, else the `AI`
/// binding when the Worker has one), which makes the host's web use
/// configured until the host knows its source cannot be used
/// (`clax_http::bot::Bot::web_check`); the source is returned too, for
/// [`Instance::start_wanted_web_check`]; it is the admin web view's check
/// ([`AdminWebView`]) too.
/// On a Worker that is not hosted (`HOSTED` is not `1`), `SITE_DOMAIN` is
/// ignored ([`site_hosts`] is none: such a Worker serves no sites), and a
/// set `PUBLIC_ORIGIN` that names no host leaves no source, with
/// `web_check` unusable from the start for the reason
/// (`crate::bot::web_or_reason`): web is off and the admin Web view says
/// why. A hosted Worker with an unusable `SITE_DOMAIN` or `PUBLIC_ORIGIN`
/// never gets here: `hosted` and the `fetch` handler refuse it (500).
fn worker_bot(
    env: &Env,
    state: &State,
    app: &mut AppState,
    test_web: Option<Arc<crate::web_source::FixtureWeb>>,
) -> (crate::bot::WorkerBot, Option<Arc<dyn clax_bot::WebSource>>) {
    // Only a configured public origin is named to the sites fetched.
    let public = var(env, "PUBLIC_ORIGIN");
    let public = Some(public.trim()).filter(|p| !p.is_empty());
    // Nor does a fetch reach the instance's own hosts: its public origin
    // and its site domain.
    let check = Arc::new(clax_bot::web::HostCheck::default());
    let (web, why) = crate::bot::web_or_reason(site_hosts(env).and_then(|sites| {
        crate::bot::web_source(
            env,
            test_web,
            public,
            sites.as_ref().map(|s| s.domain()),
            check.clone(),
            state,
        )
    }));
    if let Some(why) = why {
        check.set(clax_bot::web::WebCheck::Unusable(why));
    }
    let kek_secret = env
        .secret("CLAX_KEK")
        .map(|v| v.to_string())
        .unwrap_or_default();
    let kek = match crate::bot::kek_of(&kek_secret) {
        Ok(Some(k)) => Some(k),
        Ok(None) => {
            worker::console_warn!("CLAX_KEK is not set: ClaxBot stores and opens no model key");
            None
        }
        Err(why) => {
            worker::console_error!("{why}: ClaxBot stores and opens no model key");
            None
        }
    };
    let sandbox = crate::bot::sandbox(env).map_err(|e| {
        worker::console_error!("ClaxBot is off: its sandbox could not be made: {e}");
    });
    let enabled = sandbox.is_ok();
    let sandbox = sandbox.unwrap_or_else(|()| Arc::new(clax_server::bot::UnavailableSandbox));
    let mut first = crate::bot::routes_bot(kek, enabled, Arc::new(clax_http::bot::NoRuns));
    first.catalog_url = catalog_url(env);
    let (events, views, keys) = (first.events.clone(), first.views.clone(), first.keys());
    let (first_catalog_url, catalog_flight) =
        (first.catalog_url.clone(), first.catalog_flight.clone());
    app.bot = Arc::new(first);
    // The server's own host, over the state the routes see.
    let server_host = Arc::new(clax_server::bot::ServerHost::new(app.clone()));
    let host: Arc<dyn clax_bot::BotHost> = server_host.clone();
    let (bot, kicks) = crate::bot::WorkerBot::new(crate::bot::Parts {
        store: app.store.clone(),
        sandbox,
        host,
        enabled,
        keys: keys.clone(),
        events: events.clone(),
        web: web.clone(),
        resume_after: resume_after(env),
    });
    // A run's end may start a follow-up: it goes to the driver as the
    // routes' wakes do, and wants the alarm.
    server_host.set_runs(kicks.clone());
    app.bot = Arc::new(clax_http::bot::Bot {
        kek: keys.kek,
        env_key: None,
        enabled,
        views,
        runs: kicks,
        events,
        catalog_url: first_catalog_url,
        catalog_flight,
        web_configured: if web.is_some() {
            clax_bot::web::WebShape::BOTH
        } else {
            clax_bot::web::WebShape::default()
        },
        web_check: check,
        admin_web_check: web.clone().map(|w| {
            Arc::new(AdminWebView(worker::send::SendWrapper::new(w)))
                as Arc<dyn clax_http::bot::AdminWebCheck>
        }),
        joins: None,
    });
    (bot, web)
}

/// How far ahead the alarm is kept while ClaxBot drives:
/// `crate::bot::RESUME_AFTER`, or with the test routes on,
/// `CLAX_TEST_RESUME_AFTER_MS` (a test that waits for a resume from the
/// alarm alone).
fn resume_after(env: &Env) -> std::time::Duration {
    let set = (var(env, "CLAX_TEST_ROUTES") == "1")
        .then(|| var(env, "CLAX_TEST_RESUME_AFTER_MS").parse::<u64>().ok())
        .flatten()
        .filter(|ms| *ms >= 1_000);
    set.map_or(crate::bot::RESUME_AFTER, std::time::Duration::from_millis)
}

/// How old a batch of page views is written, when not
/// `clax_http::analytics::MAX_AGE` (`None`): with the test routes on,
/// `CLAX_TEST_ANALYTICS_BATCH_MS`, at least 1 ms (a test that waits for the
/// alarm to write a batch).
fn analytics_batch_age(env: &Env) -> Option<std::time::Duration> {
    (var(env, "CLAX_TEST_ROUTES") == "1")
        .then(|| var(env, "CLAX_TEST_ANALYTICS_BATCH_MS").parse::<u64>().ok())
        .flatten()
        .filter(|ms| *ms >= 1)
        .map(std::time::Duration::from_millis)
}

/// The storage key of the web fixtures `POST /_worker/web-fixtures` last
/// loaded, so a restart's instance (a rebuilt server, or a new process on
/// the same state) answers as the one before it.
const WEB_FIXTURES_KEY: &str = "web_fixtures";

/// The test mode's web source, with `CLAX_TEST_ROUTES` and `CLAX_TEST_WEB`
/// both `1` (else `None`): scripted by the fixtures last loaded, or by none.
fn test_web(state: &State, env: &Env) -> Result<Option<Arc<crate::web_source::FixtureWeb>>> {
    if var(env, "CLAX_TEST_ROUTES") != "1" || var(env, "CLAX_TEST_WEB") != "1" {
        return Ok(None);
    }
    let web = crate::web_source::FixtureWeb::default();
    if let Some(kept) = kv_get(state, WEB_FIXTURES_KEY)? {
        let v: serde_json::Value = serde_json::from_str(&kept).map_err(rust_err)?;
        web.load(&v).map_err(rust_err)?;
    }
    Ok(Some(Arc::new(web)))
}

/// Where the alarm and the pricing routes fetch the price catalog:
/// tokenulator.dev's ([`clax_core::config::PRICE_CATALOG_URL`]); with the
/// test routes on (`CLAX_TEST_ROUTES` = `1`), the var
/// `CLAX_BOT__PRICE_CATALOG_URL` (none when it is unset, empty or `off`), so no
/// test instance reaches tokenulator.dev.
fn catalog_url(env: &Env) -> Option<String> {
    if var(env, "CLAX_TEST_ROUTES") == "1" {
        clax_core::config::catalog_url_of(&var(env, "CLAX_BOT__PRICE_CATALOG_URL"))
            .map(String::from)
    } else {
        Some(clax_core::config::PRICE_CATALOG_URL.to_string())
    }
}

/// The seats and presence the object keeps across a wake.
#[derive(Default, Serialize, Deserialize)]
struct Kept {
    #[serde(default)]
    seats: Vec<clax_core::seats::KeptSeat>,
    #[serde(default)]
    presence: Vec<clax_core::presence::KeptPresence>,
}

impl Instance {
    /// Starts the web source's check in the background when a decision on
    /// web use made with web use on asked for one
    /// (`clax_http::bot::Bot::web_check`, asked in
    /// `clax_server::bot::web_configured`, which every run's start,
    /// whatever started it, and the person's and the admin's views go
    /// through). It never waits. A check asked for while the last one's
    /// back-off runs is declined (`crate::web_source::ProbePlan`) and the
    /// ask is dropped with it: nothing is lost, because the source stays
    /// configured meanwhile and the next decision with web on asks again.
    fn start_wanted_web_check(&self) {
        if self.app.bot.web_check.take_wanted()
            && let Some(web) = &self.web
        {
            web.start_check();
        }
    }

    /// The server `role` runs over the object's own database (see the
    /// module docs' Roles).
    pub(crate) fn build(
        role: Role,
        state: &State,
        env: &Env,
        content: &std::result::Result<Arc<dyn ContentStore>, String>,
        apps: &Arc<clax_http::app_access::AppSites>,
        docs: Option<&Rc<crate::app_docs::ObjectDocs>>,
    ) -> Result<Rc<Instance>> {
        Self::build_on(role, state, env, content, apps, docs, false)
    }

    /// The artifact role's server over an empty database in memory, with a
    /// token of its own made now: what a clax's object that holds no copy
    /// answers its site's requests with (`crate::clax`'s Before a copy),
    /// as the instance answered them for an artifact it does not hold. It
    /// reads and writes nothing of the object's storage.
    pub(crate) fn build_absent(
        state: &State,
        env: &Env,
        content: &std::result::Result<Arc<dyn ContentStore>, String>,
        apps: &Arc<clax_http::app_access::AppSites>,
        docs: Option<&Rc<crate::app_docs::ObjectDocs>>,
    ) -> Result<Rc<Instance>> {
        Self::build_on(Role::Artifact, state, env, content, apps, docs, true)
    }

    /// [`Instance::build`], over a database in memory when `absent`
    /// ([`Instance::build_absent`]).
    fn build_on(
        role: Role,
        state: &State,
        env: &Env,
        content: &std::result::Result<Arc<dyn ContentStore>, String>,
        apps: &Arc<clax_http::app_access::AppSites>,
        docs: Option<&Rc<crate::app_docs::ObjectDocs>>,
        absent: bool,
    ) -> Result<Rc<Instance>> {
        let content = content.clone().map_err(worker::Error::RustError)?;
        let hosted = hosted(env)?;
        let pages: Rc<dyn clax_do_vfs::PageStore> = if absent {
            Rc::new(crate::store::MemPages::default())
        } else {
            Rc::new(DoPageStore::new(state.storage())?)
        };
        // A clax's file is named by its object's ID: an isolate holds many
        // at once, and they must not share one in the VFS's registry.
        let file = match role {
            Role::Instance => DB_FILE.to_string(),
            Role::Artifact | Role::Shell if absent => format!("absent-{}.db", state.id()),
            Role::Artifact => format!("clax-{}.db", state.id()),
            // Beside the shell object's access store (`shell-<ID>.db`).
            Role::Shell => format!("shell-copy-{}.db", state.id()),
        };
        let (conn, db) = clax_do_vfs::open(&file, pages)
            .map_err(rust_err)?
            .into_parts();
        let home = Home::at("/clax".into());
        let clock: Arc<dyn clax_core::working::Clock> = Arc::new(clax_core::working::SystemClock);
        let store =
            Arc::new(Store::open_on(&home, conn, clock.clone(), content).map_err(rust_err)?);
        // Each clax's documents are in its own object (`crate::app_docs`):
        // the instance reaches them there, the object's server in process.
        let app_data: Arc<dyn clax_http::app_data_host::AppDataHost> = match (role, docs) {
            (Role::Instance, _) => Arc::new(clax_http::app_data_host::MovingAppData::new(
                crate::app_docs::AppDocs::new(env.clone()),
                store.clone(),
            )),
            // The instance moved the artifact's rows before it handed the
            // copy over; this store has none to move, and never imports.
            // Its changes' audit records are the instance's to copy, when
            // it is told of them (`crate::clax`).
            (Role::Artifact, Some(docs)) => {
                Arc::new(clax_http::app_data_host::MovingAppData::without_audit(
                    clax_http::app_data_host::NoImport(crate::app_docs::ObjectHost(
                        worker::send::SendWrapper(docs.clone()),
                    )),
                    store.clone(),
                ))
            }
            (Role::Artifact, None) => Arc::new(clax_http::app_data_host::NoAppData),
            // A clax's shell object's server holds none of the documents:
            // it reaches them in the clax's own object, as the instance does,
            // moving nothing and copying no audit record.
            (Role::Shell, _) => Arc::new(clax_http::app_data_host::MovingAppData::without_audit(
                clax_http::app_data_host::NoImport(crate::app_docs::AppDocs::new(env.clone())),
                store.clone(),
            )),
        };
        let token = match role {
            Role::Instance => owner_token(state, env)?,
            Role::Artifact | Role::Shell if absent => random_hex(32)?,
            // Its own, made at its first copy (it builds no server before
            // one): never the owner's.
            Role::Artifact | Role::Shell => kv_get(state, crate::clax::OWN_TOKEN_KEY)?
                .ok_or_else(|| rust_err("a clax's object serves only once it holds a copy"))?,
        };
        let public = var(env, "PUBLIC_ORIGIN");
        let base = if public.is_empty() {
            "http://localhost".to_string()
        } else {
            public.trim_end_matches('/').to_string()
        };
        let (shutdown_tx, shutdown) = tokio::sync::watch::channel(false);
        let mut app = AppState::assemble(clax_http::state::StateParts {
            started_at: store.now(),
            store,
            home,
            token,
            require_credential: false,
            version: clax_server::VERSION,
            shutdown,
            self_base: base.clone(),
            browser_base: base,
            codex: clax_realtime::push::CodexPush::default(),
            sample: Arc::new(clax_sample::Sampler::disabled()),
            clock,
            // Graces wait for the alarm, not a timer that keeps the object up.
            question_sleeper: Arc::new(clax_realtime::questions::SweptGraces),
            agent_timer: Arc::new(clax_http::agent::TokioTimer::default()),
            extension_id: String::new(),
            terminal_after_s: clax_core::config::TERMINAL_AFTER_S,
            // Loopback: the most restrictive bind (invites need a LAN one).
            bind: std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
            port: 0,
            hosted,
            web: Arc::new(crate::web::WebUi),
            embed: None,
        })
        .map_err(rust_err)?;
        // Each artifact's object, not the default (no stores on wasm32).
        app.app_data = app_data;
        // Each clax's access record is its shell object's (`crate::shell`),
        // moved there from the instance's rows; a clax's own server keeps
        // none.
        // A clax's own server reaches its shell object directly, and
        // decides its site by the app object its host keeps.
        app.access = match role {
            Role::Instance => Arc::new(clax_http::access_host::MovingAccess::new(
                crate::shell::WorkerAccess::new(env.clone()),
                app.store.clone(),
                app.hosted.is_some(),
            )),
            // One that holds no copy has no record to have moved.
            Role::Artifact | Role::Shell if absent => {
                Arc::new(crate::shell::WorkerAccess::new(env.clone()))
            }
            Role::Artifact => Arc::new(crate::shell::ClaxAccess::new(env.clone())),
            // The shell object's own store, in this object.
            Role::Shell => crate::shell::OwnAccess::of(state, env)?,
        };
        // Each clax's threads move to its shell object (`crate::shell`'s
        // The clax's threads), whose own server answers them from there.
        match role {
            Role::Instance => {
                app.set_thread_host(Arc::new(crate::shell::WorkerThreads::new(env.clone())))
            }
            Role::Shell if !absent => {
                app.threads = Arc::new(clax_http::thread_host::MovingThreads::clax_side(
                    crate::shell::OwnThreads::of(state, env)?,
                    app.store.clone(),
                ))
            }
            _ => {}
        }
        // The shell object's server takes a browser by its ticket alone.
        app.ticket_gate = role == Role::Shell;
        if role == Role::Artifact {
            app.apps = apps.clone();
            // The server built last is the one told.
            apps.clear_on_change();
            app.watch_apps();
        }
        // Its site's handshake states are signed with a key of the
        // object's own, made once and kept in its storage alone; one that
        // holds no copy neither reads nor writes its storage, and makes one
        // for its life.
        if role == Role::Artifact {
            let kept = if absent {
                random_hex(32)?
            } else if let Some(k) = kv_get(state, crate::clax::STATE_KEY_KEY)? {
                k
            } else {
                let made = random_hex(32)?;
                kv_put(state, crate::clax::STATE_KEY_KEY, &made)?;
                made
            };
            app.site_state_key = Some(state_key_of(&kept)?);
        }
        // A clax's visitors are known by its artifact's own keys, which
        // its copies carry.
        if role.of_a_clax() && !absent {
            let kept = kv_get(state, crate::clax::VISITOR_KEYS_KEY)?
                .ok_or_else(|| rust_err("a clax's object holds no visitor keys"))?;
            app.site_keys = Some(serde_json::from_str(&kept).map_err(rust_err)?);
        }
        let age = analytics_batch_age(env).unwrap_or(clax_http::analytics::MAX_AGE);
        app.analytics = Arc::new(match role {
            Role::Instance => clax_http::analytics::Analytics::with_max_age(age),
            // Its views' sums are the instance's, handed over from its alarm.
            Role::Artifact | Role::Shell => clax_http::analytics::Analytics::handing_off(age),
        });
        // What a clax's server cannot answer from its copy goes to the
        // instance (`clax_http::clax_link`), and its documents' changes are
        // told there.
        let heard = match role {
            Role::Instance => None,
            Role::Artifact | Role::Shell if absent => None,
            Role::Artifact | Role::Shell => {
                let aid = kv_get(state, crate::clax::ARTIFACT_KEY)?
                    .ok_or_else(|| rust_err("a clax's object holds no artifact"))?;
                app.instance_link = Some(Arc::new(crate::clax::WorkerInstanceLink::new(
                    env.clone(),
                    aid.clone(),
                )));
                Some(clax_http::clax_link::DocsHeard::new(&app.events, &aid))
            }
        };
        app.clax_app = Arc::new(clax_app(env)?);
        if role == Role::Instance {
            erase_deleted(&app);
            // Each person new to the instance is seeded with the web
            // build's quickstart, when the build carries one (no Worker
            // setting turns it off).
            app.quickstart = clax_core::quickstart::Release::from_tree(&*app.web).map(Arc::new);
            // Each artifact's site is its own object's.
            app.site_host = Arc::new(crate::clax::WorkerSites::new(env.clone()));
            // Its relays' numbering outlives this server (a wake).
            app.relay_marks = Arc::new(KvRelayMarks(worker::send::SendWrapper(
                state.storage().sql(),
            )));
            // A browser session's clax topics are carried by the clax's
            // shell object (`crate::clax`'s The shell object).
            app.clax_stream = Some(CLAX_STREAM);
        }
        // A test's scripted provider listens on a loopback http port; only
        // the test vars, never a setting an admin reaches, let the key go
        // there (the Worker otherwise sends it to public https hosts alone).
        if var(env, "CLAX_TEST_ROUTES") == "1" && var(env, "CLAX_TEST_LOOPBACK_PROVIDER") == "1" {
            app.store.set_base_url_policy(
                clax_store::bot_settings::BaseUrlPolicy::HostedLoopbackForTests,
            );
        }
        // What `/healthz` reports: the commit deployed (build_commit) and
        // the deploy's build identity (the `CLAX_BUILD` var).
        clax_core::set_build_commit(build_commit(&var(env, "CLAX_BUILD_COMMIT")));
        app.build = Some(var(env, "CLAX_BUILD")).filter(|b| !b.is_empty());
        app.feedback = feedback_of(env, &app);
        let (bot, web, test_web) = match role {
            Role::Instance => {
                let test_web = test_web(state, env)?;
                let (bot, web) = worker_bot(env, state, &mut app, test_web.clone());
                (Some(bot), web, test_web)
            }
            Role::Artifact | Role::Shell => (None, None, None),
        };
        app.seats
            .set_limits(clax_core::seats::SeatLimits::from_env(|k| {
                Some(var(env, k)).filter(|v| !v.is_empty())
            }));
        // Before anyone can take a seat or report: what the last server held.
        let kept_json = if absent {
            String::new()
        } else {
            kv_get(state, "live")?.unwrap_or_default()
        };
        if let Ok(k) = serde_json::from_str::<Kept>(&kept_json) {
            app.seats.restore(&k.seats);
            app.presence.restore(&k.presence);
        }
        match role {
            Role::Instance => {
                install_git_remotes(&app, env);
                clax_server::start_listeners(&app);
            }
            // The stream hub's and the seats' listeners alone: no git
            // remotes, linked threads, people or jobs listeners.
            Role::Artifact | Role::Shell => {
                let _ = app.start_listeners();
            }
        }
        let sync = (role == Role::Instance).then(|| clax_http::site_host::SiteSync::new(&app));
        // A clax's server reads its page views' open day now, as it is
        // built, never at a request (`InstanceDo::revive` reads the
        // instance's at its first event).
        if role.of_a_clax()
            && app.hosted.is_some()
            && let Err(e) = app.analytics.sweep(&app.store)
        {
            worker::console_warn!("reading the page views failed: {e}");
        }
        let router = clax_server::router::build_router(app.clone());
        let inst = Rc::new(Instance {
            app,
            router,
            sockets: RefCell::default(),
            sql: state.storage().sql(),
            kept: RefCell::new(kept_json),
            graced: Cell::new(false),
            analytics_read: Cell::new(false),
            bot,
            heard,
            relayed: RefCell::default(),
            sync,
            access_passed: Cell::new(role.of_a_clax()),
            docs_passed: Cell::new(
                role.of_a_clax()
                    || crate::app_docs::PassAt::of(
                        kv_peek(state, crate::app_docs::DOCS_PASS_KEY)?.as_deref(),
                    ) == crate::app_docs::PassAt::Done,
            ),
            web,
            test_web,
            _shutdown: shutdown_tx,
            _db: db,
        });
        // The hubs wake this task whenever they queue frames, from whatever
        // task dispatched them.
        let wake = Arc::new(tokio::sync::Notify::new());
        let tell = wake.clone();
        inst.app
            .stream
            .on_queue(Arc::new(move || tell.notify_one()));
        let tell = wake.clone();
        inst.app
            .live_layers
            .on_queue(Arc::new(move || tell.notify_one()));
        // A session ended: its streams and live sockets close at once.
        let tell = wake.clone();
        inst.app
            .session_ends
            .on_end(Arc::new(move || tell.notify_one()));
        let weak: Weak<Instance> = Rc::downgrade(&inst);
        wasm_bindgen_futures::spawn_local(async move {
            loop {
                wake.notified().await;
                let Some(inst) = weak.upgrade() else { return };
                inst.settle().await;
            }
        });
        Ok(inst)
    }

    /// Drops what its sockets carry, the sockets kept: what a server built
    /// anew in its place starts from (they reopen at its first event).
    pub(crate) fn let_go_of_sockets(&self) {
        self.sockets.borrow_mut().clear();
    }

    /// Sends every socket what it has; closes those that ended; checks
    /// again the room sockets that asked ([`RoomStep::Recheck`]: a new
    /// version, or for a site holder's a change to who may read), and
    /// judges each by what the check finds ([`Instance::judge`]).
    pub(crate) async fn settle(&self) {
        let recheck = self.drain_all();
        for (key, check) in recheck {
            let found = check.standing(&self.app).await;
            self.judge(&key, found).await;
        }
    }

    /// Checks again every room socket held for its pass's renewal (rule
    /// 10), as the alarm does: each resumes, stays held, or closes.
    pub(crate) async fn recheck_held(&self) {
        let held: Vec<(String, RoomCheck)> = self
            .sockets
            .borrow_mut()
            .iter_mut()
            .filter_map(|(k, s)| match &mut s.carried {
                Carried::Room(r) if r.held_since().is_some() => Some((k.clone(), r.check())),
                Carried::Held(h) => {
                    h.check.follow(h.hold.as_ref());
                    Some((k.clone(), h.check.clone()))
                }
                _ => None,
            })
            .collect();
        for (key, check) in held {
            let found = check.standing(&self.app).await;
            self.judge(&key, found).await;
        }
        self.settle().await;
    }

    /// How many room sockets are held for their pass's renewal: the alarm
    /// checks them again every `ASK_AGAIN_S` meanwhile.
    pub(crate) fn held_count(&self) -> usize {
        self.sockets
            .borrow()
            .values()
            .filter(|s| match &s.carried {
                Carried::Room(r) => r.held_since().is_some(),
                Carried::Held(_) => true,
                _ => false,
            })
            .count()
    }

    /// What check `found` does to room socket `key` (rule 10,
    /// [`room::held_after`]): it closes; it is held, which its attachment
    /// keeps; or it stays, and what its page sent while it was held is
    /// handed to it in order and what its rooms kept for it is sent. A
    /// socket held across a wake ([`Carried::Held`]) is opened again
    /// first.
    async fn judge(&self, key: &str, found: Standing) {
        let now = self.app.apps.now();
        let (ws, was, verdict, reopen, renewed) = {
            let mut sockets = self.sockets.borrow_mut();
            let Some(s) = sockets.get_mut(key) else {
                return;
            };
            match &mut s.carried {
                Carried::Room(room) => {
                    // Held while its check ran, too: what its page sent
                    // meanwhile waits to be handed over.
                    let was = room.held_since().or(room.holds().then_some(now));
                    let verdict = room.judge(now, found);
                    (
                        s.ws.clone(),
                        was,
                        verdict.map(|c| (c, room.held_since())),
                        false,
                        None,
                    )
                }
                Carried::Held(h) => {
                    let was = h.since;
                    let verdict = room::held_after(now, Some(found), &mut h.since);
                    let stays = verdict.is_none() && h.since.is_none();
                    // Reopened by the pass it lives by now: the renewal its
                    // check was answered with.
                    h.check.follow(h.hold.as_ref());
                    let site = h.check.site.clone();
                    (
                        s.ws.clone(),
                        was,
                        verdict.map(|c| (c, h.since)),
                        stays,
                        site,
                    )
                }
                _ => return,
            }
        };
        if let Some(((code, why), _)) = verdict {
            self.close(key, code, why);
            return;
        }
        // Neither held nor freed: nothing changes.
        if was.is_none() && !reopen && self.held_now(key).is_none() {
            return;
        }
        let Ok(Some(mut att)) = ws.deserialize_attachment::<Attachment>() else {
            return;
        };
        let since = self.held_now(key);
        if since.is_some() {
            // Held now, or still: its attachment says so across a wake.
            if was.is_none() || att.held.is_none() {
                att.held = since;
                let _ = ws.serialize_attachment(&att);
            }
            return;
        }
        // It stays: opened again first if it was held across a wake.
        if reopen {
            if renewed.is_some() {
                att.site = renewed;
            }
            let opened = room::reopen(
                &self.app,
                &att.aid,
                &att.peer,
                &att.rooms,
                &att.creds,
                att.site.as_ref(),
            )
            .await;
            match opened {
                Some(Ok((r, first))) => {
                    for f in first {
                        let _ = ws.send_with_str(f);
                    }
                    att.rooms = r.joined();
                    if let Some(s) = self.sockets.borrow_mut().get_mut(key) {
                        s.carried = Carried::Room(Box::new(r));
                    }
                }
                Some(Err(RoomStep::Close(c, r))) => {
                    self.close(key, c, r);
                    return;
                }
                // Stale again before it opened: held again from now.
                Some(Err(RoomStep::Recheck(check))) => {
                    if let Some(s) = self.sockets.borrow_mut().get_mut(key) {
                        let hold = check.hold(&self.app);
                        s.carried = Carried::Held(Box::new(HeldRoom {
                            check,
                            since: Some(now),
                            hold,
                        }));
                    }
                    att.held = Some(now);
                    let _ = ws.serialize_attachment(&att);
                    return;
                }
                _ => {
                    self.close(key, 1008, "the room could not be reopened");
                    return;
                }
            }
        }
        att.held = None;
        // What its page sent while it was held, in order.
        let stashed = self.take_stash(key);
        if let Some(s) = self.sockets.borrow_mut().get_mut(key)
            && let Carried::Room(room) = &mut s.carried
        {
            for t in stashed {
                for f in room.message(&t) {
                    let _ = ws.send_with_str(f);
                }
            }
            att.rooms = room.joined();
        }
        let _ = ws.serialize_attachment(&att);
        self.drain(key);
    }

    /// Since when socket `key` is held, if it is a held room socket.
    fn held_now(&self, key: &str) -> Option<i64> {
        match self.sockets.borrow().get(key).map(|s| &s.carried) {
            Some(Carried::Room(r)) => r.held_since(),
            Some(Carried::Held(h)) => h.since,
            _ => None,
        }
    }

    /// Keeps text `t` that the page of held socket `key` sent, after what
    /// it sent before; `false` when that passes [`MAX_STASH`].
    fn stash(&self, key: &str, t: &str) -> bool {
        let k = stash_key(key);
        let mut kept: Vec<String> = kv_get(&self.sql, &k)
            .ok()
            .flatten()
            .and_then(|j| serde_json::from_str(&j).ok())
            .unwrap_or_default();
        kept.push(t.to_string());
        if kept.iter().map(String::len).sum::<usize>() > MAX_STASH {
            return false;
        }
        match serde_json::to_string(&kept) {
            Ok(j) => kv_put(&self.sql, &k, &j).is_ok(),
            Err(_) => false,
        }
    }

    /// What the page of socket `key` sent while it was held, forgotten
    /// here.
    fn take_stash(&self, key: &str) -> Vec<String> {
        let k = stash_key(key);
        let kept = kv_peek(&self.sql, &k)
            .ok()
            .flatten()
            .and_then(|j| serde_json::from_str(&j).ok())
            .unwrap_or_default();
        let _ = self.forget_stash(key);
        kept
    }

    /// Forgets what the page of socket `key` sent while it was held.
    fn forget_stash(&self, key: &str) -> Result<()> {
        if kv_peek(&self.sql, &stash_key(key))?.is_some() {
            kv_delete(&self.sql, &stash_key(key))?;
        }
        Ok(())
    }

    /// [`Instance::drain`] for every socket with something pending: the
    /// room sockets to check again, with what to check them by.
    fn drain_all(&self) -> Vec<(String, RoomCheck)> {
        let keys: Vec<String> = self
            .sockets
            .borrow()
            .iter()
            .filter(|(_, s)| match &s.carried {
                Carried::Stream(c) => c.pending(),
                Carried::Live(_) | Carried::Room(_) => true,
                Carried::Held(_) => false,
            })
            .map(|(k, _)| k.clone())
            .collect();
        keys.into_iter()
            .filter_map(|k| self.drain(&k).map(|check| (k, check)))
            .collect()
    }

    fn close(&self, key: &str, code: u16, reason: &str) {
        let removed = self.sockets.borrow_mut().remove(key);
        if let Some(s) = removed {
            if matches!(s.carried, Carried::Room(_) | Carried::Held(_)) {
                let _ = self.forget_stash(key);
            }
            let _ = s.ws.close(Some(code), Some(reason));
        }
    }

    /// Sends socket `key` what it carries has; closes it once that has
    /// ended. A room socket that asks to be checked again answers what to
    /// check it by.
    fn drain(&self, key: &str) -> Option<RoomCheck> {
        let mut sockets = self.sockets.borrow_mut();
        let s = sockets.get_mut(key)?;
        let mut end: Option<(u16, &'static str)> = None;
        let mut recheck = None;
        match &mut s.carried {
            Carried::Stream(conn) => {
                let session_ended = conn.session_ended();
                match conn.drain() {
                    Some(frames) => {
                        for f in frames {
                            if s.ws.send_with_str(String::from_utf8_lossy(&f)).is_err() {
                                break;
                            }
                        }
                    }
                    // Its session stopped reading the clax
                    // (`clax_realtime::session_ends`).
                    None if session_ended => end = Some((1008, "the session ended")),
                    None => end = Some((1000, "the stream ended")),
                }
            }
            Carried::Live(live) => {
                for step in live.drain() {
                    match step {
                        LiveStep::Send(t) => {
                            let _ = s.ws.send_with_str(t);
                        }
                        LiveStep::Close(c, r) => end = Some((c, r)),
                    }
                }
            }
            Carried::Room(room) => {
                // The pass it lives by changed (its renewal answered, or a
                // newer one its browser presented): kept for a wake.
                if let Some(site) = room.follow_pass()
                    && let Ok(Some(mut att)) = s.ws.deserialize_attachment::<Attachment>()
                {
                    att.site = Some(site);
                    let _ = s.ws.serialize_attachment(&att);
                }
                for step in room.drain() {
                    match step {
                        RoomStep::Send(t) => {
                            let _ = s.ws.send_with_str(t);
                        }
                        RoomStep::Close(c, r) => end = Some((c, r)),
                        RoomStep::Recheck(c) => recheck = Some(c),
                    }
                }
            }
            // Opened again only once a check finds it stays.
            Carried::Held(_) => {}
        }
        if let Some((code, reason)) = end {
            let _ = s.ws.close(Some(code), Some(reason));
            sockets.remove(key);
            let _ = self.forget_stash(key);
            return None;
        }
        recheck
    }

    /// Writes the seats held and the presence reports to the object's
    /// storage when they changed since the last write.
    fn keep(&self, state: &State) {
        let k = Kept {
            seats: self.app.seats.kept(),
            presence: self.app.presence.kept(),
        };
        let Ok(json) = serde_json::to_string(&k) else {
            return;
        };
        if *self.kept.borrow() == json {
            return;
        }
        if kv_put(state, "live", &json).is_ok() {
            *self.kept.borrow_mut() = json;
        }
    }
}

/// Closes every socket `state` holds as a deleted artifact's closes on
/// the instance: a live layers' socket 4410 `artifact deleted`
/// (`clax_server::routes::live_layers::CLOSE_DELETED`), a room socket 4403
/// `revoked`, a stream 1000, whose client then finds the clax's own stream
/// gone (404) and refuses its topics.
pub(crate) fn close_deleted(state: &State) {
    for ws in state.get_websockets() {
        let kind = ws
            .deserialize_attachment::<Attachment>()
            .ok()
            .flatten()
            .map(|a| a.kind);
        let (code, reason) = match kind {
            Some(Kind::Live) => (
                clax_server::routes::live_layers::CLOSE_DELETED,
                "artifact deleted",
            ),
            Some(Kind::Room) => (4403, "revoked"),
            _ => (1000, "the artifact was deleted"),
        };
        let _ = ws.close(Some(code), Some(reason));
    }
}

/// Erases each deleted artifact's documents (`AppDataHost::erase`: its
/// object's storage, and its old documents object's while they had not
/// moved) and its shell object (`AccessHost::erase`) as the instance
/// publishes its deletion, from a task of its own.
fn erase_deleted(app: &AppState) {
    use tokio::sync::broadcast::error::RecvError;
    let mut rx = app.events.subscribe();
    let host = app.app_data.clone();
    let access = app.access.clone();
    wasm_bindgen_futures::spawn_local(async move {
        loop {
            let aid = match rx.recv().await {
                Ok(e) => match e.event {
                    clax_core::Event::ArtifactDeleted { artifact_id } => artifact_id,
                    _ => continue,
                },
                Err(RecvError::Lagged(n)) => {
                    worker::console_error!(
                        "{n} events passed unread: a deleted artifact's store may be kept"
                    );
                    continue;
                }
                Err(RecvError::Closed) => return,
            };
            let Ok(id) = clax_core::ArtifactId::parse(&aid) else {
                continue;
            };
            if let Err(e) = host.erase(&id).await {
                worker::console_error!("the store of deleted artifact {aid} was not erased: {e}");
            }
            // Its shell object too; one not erased now is erased by the
            // access pass (`clax_http::access_host::pass`).
            if let Err(e) = access.erase(&id).await {
                worker::console_error!("the shell of deleted artifact {aid} was not erased: {e}");
            }
        }
    });
}

/// The most bytes of one request's body the object reads. The daemon's
/// routes take more (a publish up to 96 MiB), but on the Worker the body,
/// its parse and what is made of it share one isolate's 128 MB with every
/// object in it: here a request body is at most 16 MiB, and a push to the
/// stand-in at most 12 MiB.
const MAX_BODY: usize = 16 << 20;
/// The most bytes of the body of a request that carries no credential (no
/// `Authorization` and no `Cookie`): what setup, sign-in and naming a guest
/// send, with room to spare.
const MAX_ANONYMOUS_BODY: usize = 256 << 10;
/// The most bytes of request bodies the object holds at once, across every
/// request it is reading or serving: past it a request is refused 429
/// before more is read, so concurrent bodies cannot exhaust the isolate.
const BODY_BUDGET: usize = 32 << 20;

/// 413 `body_too_large`, as the router answers a body over a route's limit.
fn too_large() -> Result<Response> {
    refused(
        axum::http::StatusCode::PAYLOAD_TOO_LARGE,
        "body_too_large",
        "the request body is too large",
    )
}

/// 429 `limit_reached`: the body would take the object past [`BODY_BUDGET`].
fn busy() -> Result<Response> {
    refused(
        axum::http::StatusCode::TOO_MANY_REQUESTS,
        "limit_reached",
        "the instance is reading too many request bodies; try again shortly",
    )
}

fn refused(status: axum::http::StatusCode, code: &'static str, message: &str) -> Result<Response> {
    use axum::response::IntoResponse;
    Response::try_from(clax_http::error::ApiError::new(status, code, message).into_response())
}

/// The bytes of request bodies the object holds (see [`BODY_BUDGET`]).
#[derive(Default)]
pub(crate) struct BodyBudget {
    held: Cell<usize>,
}

/// The bytes of a [`BodyBudget`] one request holds, given back when it is
/// dropped: once the request was answered, or when its future is dropped.
pub(crate) struct BodyHold<'a> {
    budget: &'a BodyBudget,
    held: usize,
}

impl BodyBudget {
    pub(crate) fn hold(&self) -> BodyHold<'_> {
        BodyHold {
            budget: self,
            held: 0,
        }
    }
}

impl BodyHold<'_> {
    /// Holds `to` bytes in all (never fewer than it holds); `false`, with
    /// nothing more held, when that would pass the budget.
    fn grow_to(&mut self, to: usize) -> bool {
        if to <= self.held {
            return true;
        }
        let total = self.budget.held.get() + (to - self.held);
        if total > BODY_BUDGET {
            return false;
        }
        self.budget.held.set(total);
        self.held = to;
        true
    }
}

impl Drop for BodyHold<'_> {
    fn drop(&mut self) {
        let total = self.budget.held.get();
        self.budget.held.set(total.saturating_sub(self.held));
    }
}

/// The most bytes of the body of a request: [`MAX_ANONYMOUS_BODY`] for one
/// that presents no credential, else [`MAX_BODY`].
fn body_limit(authorization: bool, cookie: bool) -> usize {
    if authorization || cookie {
        MAX_BODY
    } else {
        MAX_ANONYMOUS_BODY
    }
}

/// `req`'s body limit ([`body_limit`]) and its declared length, when it
/// declares one; `None` for a request without a body (`GET`, `HEAD`).
fn declared_body(req: &Request) -> Result<Option<(usize, Option<u64>)>> {
    if matches!(req.method(), worker::Method::Get | worker::Method::Head) {
        return Ok(None);
    }
    let headers = req.headers();
    // A call between objects (a site request a clax's server handed over)
    // carries what its sender let in.
    let internal = req.url()?.host_str() == Some(crate::INSTANCE_INTERNAL);
    let limit = body_limit(
        internal || headers.has("authorization")?,
        headers.has("cookie")?,
    );
    let declared = headers
        .get("content-length")?
        .and_then(|v| v.trim().parse::<u64>().ok());
    Ok(Some((limit, declared)))
}

/// Whether `req` has a body that declares no length (chunked): one the
/// Worker relays to the object itself (`forward_undeclared` in the crate
/// root), which then refuses it past its limit as it reads.
pub(crate) fn undeclared_body(req: &Request) -> Result<bool> {
    Ok(matches!(declared_body(req)?, Some((_, None))) && req.inner().body().is_some())
}

/// 413 for a request whose declared body is over its limit, which the
/// Worker answers before handing it to the object (an object's answer to a
/// body it never read breaks the next request on that connection under
/// `wrangler dev`); `None` otherwise.
pub(crate) fn refuse_declared(req: &Request) -> Result<Option<Response>> {
    match declared_body(req)? {
        Some((limit, Some(n))) if n > limit as u64 => Ok(Some(too_large()?)),
        _ => Ok(None),
    }
}

/// The runtime's request as the router takes it, its body read whole
/// first: the router may read a body after the response it answers with
/// is built, and the runtime's stream cannot be read once the response
/// has been sent. A body over its limit ([`body_limit`]) is not read past
/// it: the answer is 413 (`Err`), before anything else sees the request;
/// one that would take the object past [`BODY_BUDGET`] is 429. The body's
/// bytes stay held in `hold` until it is dropped.
pub(crate) async fn http_request(
    mut req: Request,
    hold: &mut BodyHold<'_>,
) -> Result<std::result::Result<axum::http::Request<axum::body::Body>, Response>> {
    use futures_util::StreamExt;
    let method = req.method().to_string();
    let url = req.url()?;
    let mut body = Vec::new();
    if let Some((limit, declared)) = declared_body(&req)? {
        if declared.is_some_and(|n| n > limit as u64) {
            return Ok(Err(too_large()?));
        }
        // The declared length is held before any of it is read, so a body
        // that would not fit is refused unread, and the buffer never grows.
        let declared = declared.unwrap_or(0) as usize;
        if !hold.grow_to(declared) {
            return Ok(Err(busy()?));
        }
        body.reserve_exact(declared);
        // No stream: the request has no body.
        if let Ok(mut chunks) = req.stream() {
            while let Some(chunk) = chunks.next().await {
                let chunk = chunk?;
                let len = body.len() + chunk.len();
                if len > limit {
                    return Ok(Err(too_large()?));
                }
                // The buffer grows as a Vec would, within the limit, and
                // what it takes is held first.
                if len > body.capacity() {
                    let grown = len.max(body.capacity() * 2).min(limit);
                    if !hold.grow_to(grown) {
                        return Ok(Err(busy()?));
                    }
                    body.reserve_exact(grown - body.len());
                }
                body.extend_from_slice(&chunk);
            }
        }
    }
    let mut b = axum::http::Request::builder()
        .method(method.as_str())
        .uri(url.as_str());
    for (k, v) in req.headers().entries() {
        b = b.header(k, v);
    }
    b.body(axum::body::Body::from(body))
        .map(Ok)
        .map_err(rust_err)
}

impl Host {
    /// The server; one whose build failed is built again first, so a
    /// failure at a start (storage the runtime could not read then) lasts
    /// only until the next event, not until the object is evicted.
    pub(crate) fn instance(&self) -> std::result::Result<Rc<Instance>, String> {
        let built = self.inner.borrow().clone();
        if built.is_ok() {
            return built;
        }
        // A clax's object with no copy, or erased, builds nothing.
        if self.role.of_a_clax() && (self.artifact.borrow().is_none() || self.erased.get()) {
            return built;
        }
        let again = Instance::build(
            self.role,
            &self.state,
            &self.env,
            &self.content,
            &self.apps,
            self.docs.as_ref(),
        )
        .map_err(|e| e.to_string());
        if again.is_ok() {
            self.revived.set(false);
        }
        let _ = self.inner.replace(again.clone());
        again
    }

    /// What every event starts with: ClaxBot's driver started (once), the
    /// sockets the object holds but has
    /// nothing for (accepted before it hibernated or was evicted) reopened,
    /// and, once per server, a grace for each open hook question.
    pub(crate) async fn revive(&self, inst: &Rc<Instance>) {
        // ClaxBot's driver starts at the incarnation's first event.
        if let Some(bot) = &inst.bot {
            bot.start(now_ms()).await;
        }
        // A clax's server holds no hook question, and read its page views'
        // open day as it was built: it reads nothing here.
        if self.role == Role::Instance && !inst.graced.replace(true) {
            let _ = clax_http::views::question::arm_open_hooks(&inst.app).await;
        }
        // A server built anew does not know whether a day of page views is
        // still open, and wants a sweep at once until it reads it
        // (`Analytics::next_due_in`): read here, once, at its first event,
        // so a wake sets no alarm for that read alone.
        if self.role == Role::Instance
            && inst.app.hosted.is_some()
            && !inst.analytics_read.replace(true)
        {
            let a = inst.app.analytics.clone();
            if let Err(e) = inst.app.store.call(move |st| a.sweep(st)).await {
                worker::console_warn!("writing the page views failed: {e}");
            }
        }
        if self.revived.replace(true) {
            return;
        }
        for ws in self.state.get_websockets() {
            let Ok(Some(att)) = ws.deserialize_attachment::<Attachment>() else {
                let _ = ws.close(Some(1011), Some("no attachment"));
                continue;
            };
            if inst.sockets.borrow().contains_key(&att.sock) {
                continue;
            }
            self.reopen(inst, ws, att).await;
        }
    }

    /// Reopens socket `ws` as its attachment says (see the module docs);
    /// closes it when it may no longer open, and the client reconnects.
    async fn reopen(&self, inst: &Rc<Instance>, ws: WebSocket, mut att: Attachment) {
        let key = att.sock.clone();
        let carried = match att.kind {
            Kind::Stream => {
                let (creds, token) = (att.creds.clone(), inst.app.token.clone());
                let reopened = inst
                    .app
                    .store_call(move |st| creds.reopen(st, &token))
                    .await;
                let who = match reopened {
                    Ok((who, session)) if att.creds.session.is_none() || session.is_some() => who,
                    _ => {
                        let _ = ws.close(Some(1008), Some("the session ended"));
                        return;
                    }
                };
                let opened = open_stream_with(
                    &inst.app,
                    who,
                    false,
                    None,
                    None,
                    att.creds.guest,
                    att.announce,
                )
                .await;
                match opened {
                    Ok(conn) => {
                        // Admitted once already: counted again, not refused.
                        let client =
                            clax_http::socket_caps::SocketClient::of_credentials(&att.creds);
                        let mut conn = conn.holding(Some(inst.app.sockets.hold(&client)));
                        if let Some(h) = &att.creds.session {
                            conn = conn.for_session(inst.app.session_ends.watch(h));
                            // The pass the ticket gate let it in by, again
                            // (`clax_http::shell_gate::HeldPasses`).
                            if let Some(p) = &att.pass {
                                inst.app.held_passes.put(h, p);
                            }
                        }
                        att.stream = conn.stream_id().to_string();
                        Carried::Stream(Box::new(conn))
                    }
                    Err(_) => {
                        let _ = ws.close(Some(1008), Some("the stream could not be reopened"));
                        return;
                    }
                }
            }
            Kind::Live => {
                match clax_server::routes::live_layers::reopen(&inst.app, &att.aid, &att.creds)
                    .await
                {
                    Some(Ok((live, welcome))) => {
                        let _ = ws.send_with_str(welcome);
                        Carried::Live(Box::new(live))
                    }
                    Some(Err(LiveStep::Close(c, r))) => {
                        let _ = ws.close(Some(c), Some(r));
                        return;
                    }
                    _ => {
                        let _ = ws.close(Some(1008), Some("the live socket could not be reopened"));
                        return;
                    }
                }
            }
            // A site room socket held for its pass's renewal (rule 10)
            // stays held, and is opened again once a check finds it stays
            // (`Instance::judge`); the alarm checks it meanwhile.
            Kind::Room if att.held.is_some() && att.site.is_some() => {
                let check = RoomCheck {
                    aid: att.aid.clone(),
                    site: att.site.clone(),
                    session: None,
                };
                let hold = check.hold(&inst.app);
                Carried::Held(Box::new(HeldRoom {
                    check,
                    since: att.held,
                    hold,
                }))
            }
            // An app host's room socket on a clax's object: its caller is
            // decided again by the instance, which decided it first.
            Kind::Room if self.role == Role::Artifact && att.site.is_none() => {
                let decided =
                    crate::clax::room_again(&self.env, &att.aid, &att.peer, &att.creds).await;
                let opened = match decided {
                    Some(d) => Some(
                        clax_server::routes::room::RoomSocket::open_decided(
                            &inst.app, &att.aid, d, &att.rooms,
                        )
                        .await,
                    ),
                    None => None,
                };
                match opened {
                    Some(Ok((room, first))) => {
                        for f in first {
                            let _ = ws.send_with_str(f);
                        }
                        att.rooms = room.joined();
                        Carried::Room(Box::new(room))
                    }
                    Some(Err(RoomStep::Close(c, r))) => {
                        let _ = ws.close(Some(c), Some(r));
                        return;
                    }
                    _ => {
                        let _ = ws.close(Some(1008), Some("the room could not be reopened"));
                        return;
                    }
                }
            }
            Kind::Room => {
                match clax_server::routes::room::reopen(
                    &inst.app,
                    &att.aid,
                    &att.peer,
                    &att.rooms,
                    &att.creds,
                    att.site.as_ref(),
                )
                .await
                {
                    Some(Ok((room, first))) => {
                        for f in first {
                            let _ = ws.send_with_str(f);
                        }
                        att.rooms = room.joined();
                        Carried::Room(Box::new(room))
                    }
                    // Its pass's renewal not answered yet (a generation the
                    // object took while it slept): held, as a socket held
                    // before the wake is, and checked again at its alarm.
                    Some(Err(RoomStep::Recheck(check))) => {
                        let since = inst.app.apps.now();
                        att.held = Some(since);
                        let hold = check.hold(&inst.app);
                        Carried::Held(Box::new(HeldRoom {
                            check,
                            since: Some(since),
                            hold,
                        }))
                    }
                    Some(Err(RoomStep::Close(c, r))) => {
                        let _ = ws.close(Some(c), Some(r));
                        return;
                    }
                    _ => {
                        let _ = ws.close(Some(1008), Some("the room could not be reopened"));
                        return;
                    }
                }
            }
        };
        let _ = ws.serialize_attachment(&att);
        inst.sockets
            .borrow_mut()
            .insert(key.clone(), Socket { ws, carried });
        inst.drain(&key);
    }

    /// When the earliest of the object's timed work is next due (ms), as
    /// the module docs list it; `None` with nothing due.
    async fn next_due(&self, inst: &Instance) -> Option<f64> {
        let now = now_ms();
        let sweep = inst.app.next_sweep_in().map(|d| now + d.as_millis() as f64);
        let grants = match inst.app.store.call(|st| st.grants_next_due()).await {
            Ok(t) => t.map(|t| t.timestamp_millis() as f64),
            // Unknown: look again a sweep period from now.
            Err(_) => Some(now),
        };
        // A queue lease's lapse, announced by the sweep.
        let leases = match inst.app.store.call(|st| st.next_lease_lapse()).await {
            Ok(t) => t.map(|t| t.timestamp_millis() as f64),
            Err(_) => Some(now),
        };
        let optimize = prune_wanted(
            self.wrote.get(),
            self.last_optimize.get(),
            self.prune_more.get(),
            now,
        )
        .next;
        let unseen = match inst.app.next_unseen().await {
            Ok(t) => t.map(|t| t.timestamp_millis() as f64),
            Err(_) => Some(now),
        };
        // The pass sending every artifact its copy, a batch an alarm, and
        // the owed erases, each when due.
        let pass = match &inst.sync {
            Some(sync) => sync
                .pass_due(&inst.app)
                .await
                .map(|t| t.timestamp_millis() as f64),
            None => None,
        };
        // The pass moving each clax's access record, while it owes any.
        let access = (!inst.access_passed.get()).then_some(now);
        // The pass moving each clax's documents into its object, likewise.
        let docs = (!inst.docs_passed.get()).then_some(now);
        // The pass over each clax's threads, while the store lists any owed.
        let threads = clax_http::thread_host::next_pass(&inst.app)
            .await
            .map(|t| t.timestamp_millis() as f64);
        // The next notice owed to a clax's shell object.
        let notices = match inst.app.store.call(|st| st.access_notice_next_try()).await {
            Ok(t) => t.map(|t| t.timestamp_millis() as f64),
            Err(_) => Some(now),
        };
        [
            sweep, grants, leases, optimize, unseen, pass, access, docs, threads, notices,
        ]
        .into_iter()
        .flatten()
        .reduce(f64::min)
    }

    /// The alarm's time as this object knows it ([`Host::schedule`]), for a
    /// task of its own that sets the alarm ([`alarm_within`]).
    pub(crate) fn alarm_known(&self) -> Rc<Cell<Option<Option<f64>>>> {
        self.alarm.clone()
    }

    /// What every event ends with: the seats and presence kept, and the
    /// alarm set for the next due work, no sooner than [`MIN_ALARM_MS`]
    /// from now, unless one already set fires first; deleted when nothing
    /// is due.
    pub(crate) async fn schedule(&self, inst: &Instance) {
        inst.keep(&self.state);
        let storage = self.state.storage();
        let set = match self.alarm.get() {
            Some(at) => at,
            None => match storage.get_alarm().await {
                Ok(at) => at.map(|ms| ms as f64),
                Err(_) => return,
            },
        };
        self.alarm.set(Some(set));
        let now = now_ms();
        let want = match self.role {
            Role::Instance => self.next_due(inst).await,
            // What its own state needs, read from memory alone: no query;
            // and soon while something waits for the instance.
            Role::Artifact | Role::Shell => {
                let sweep = inst.app.next_sweep_in().map(|d| now + d.as_millis() as f64);
                // Later after each failed send in a row.
                let retry = self.outbox.retry_in().map_or(0.0, |d| d.as_millis() as f64);
                let waiting = (self.outbox_due() || inst.app.analytics.handed_waiting())
                    .then_some(now + retry);
                // A held room socket is checked again every `ASK_AGAIN_S`
                // (rule 10), until it stays or closes.
                let held = (inst.held_count() > 0)
                    .then_some(now + (clax_core::access::app::ASK_AGAIN_S * 1000) as f64);
                // A shell object's access store's sends, which share the
                // object's one alarm (`crate::shell`'s What it owes).
                let resend = (self.role == Role::Shell)
                    .then(|| crate::shell::resend_at(&self.state))
                    .flatten();
                [sweep, waiting, held, resend]
                    .into_iter()
                    .flatten()
                    .reduce(f64::min)
            }
        };
        // A copy a clax's server did not take yet is sent again soon.
        let behind = inst
            .sync
            .as_ref()
            .is_some_and(|s| s.behind())
            .then_some(now);
        let want = match (want, behind) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
        .map(|at| at.max(now + MIN_ALARM_MS));
        // ClaxBot's work is wanted when it is due, now included.
        let bot = inst
            .bot
            .as_ref()
            .and_then(|b| b.due(now))
            .map(|at| at.max(now));
        let want = match (want, bot) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        match (set, want) {
            (None, None) => {}
            (Some(_), None) => {
                if storage.delete_alarm().await.is_ok() {
                    self.alarm.set(Some(None));
                }
            }
            (Some(at), Some(w)) if at <= w && at > now => {}
            (_, Some(w)) => {
                let delay = std::time::Duration::from_millis((w - now).max(0.0) as u64);
                if storage.set_alarm(delay).await.is_ok() {
                    self.alarm.set(Some(Some(now + delay.as_millis() as f64)));
                } else {
                    self.alarm.set(None);
                }
            }
        }
    }

    /// Accepts the socket for what the router opened, its first frames
    /// sent. A socket whose attachment cannot be kept is closed at once,
    /// never left accepted without one; one opened only to be closed (no
    /// live seat, no `room` declared) is accepted and closed with its code.
    fn accept(
        &self,
        inst: &Rc<Instance>,
        carried: std::result::Result<(Carried, Vec<String>), (u16, &'static str)>,
        mut att: Attachment,
    ) -> Result<Response> {
        let key = random_hex(16)?;
        let pair = WebSocketPair::new()?;
        self.state.accept_web_socket(&pair.server);
        let (carried, first) = match carried {
            Ok(c) => c,
            Err((code, reason)) => {
                let _ = pair.server.close(Some(code), Some(reason));
                return Response::from_websocket(pair.client);
            }
        };
        att.sock = key.clone();
        if let Carried::Stream(conn) = &carried {
            att.stream = conn.stream_id().to_string();
            att.announce = conn.ready_names(CLAX_STREAM_KEY);
        }
        if inst.app.ticket_gate {
            att.pass = att
                .creds
                .session
                .as_deref()
                .and_then(|h| inst.app.held_passes.get(h));
        }
        if let Err(e) = pair.server.serialize_attachment(&att) {
            let _ = pair.server.close(Some(1011), Some("no attachment"));
            return Err(e);
        }
        for f in first {
            let _ = pair.server.send_with_str(f);
        }
        inst.sockets.borrow_mut().insert(
            key.clone(),
            Socket {
                ws: pair.server,
                carried,
            },
        );
        inst.drain(&key);
        Response::from_websocket(pair.client)
    }

    /// An app host's room socket of `aid` on a clax's object, for the
    /// caller the instance decided (`crate::clax`'s App host room), on
    /// `inst`'s own rooms; `held`: `inst` is the object's server over its
    /// copy (else the one over an empty database in memory, whose rooms
    /// declare nothing: the socket is closed `not_granted` as it opens),
    /// whose alarm and kept seats follow as after any request.
    pub(crate) async fn open_decided_room(
        &self,
        inst: &Rc<Instance>,
        aid: &str,
        d: clax_server::routes::room::RoomDecision,
        held: bool,
    ) -> Result<Response> {
        if held {
            self.revive(inst).await;
        }
        let (peer, creds) = (d.peer.clone(), d.creds.clone());
        let opened = clax_server::routes::room::RoomSocket::open_decided(&inst.app, aid, d, &[])
            .await
            .map(|(r, f)| (Carried::Room(Box::new(r)), f))
            .map_err(|step| match step {
                RoomStep::Close(c, r) => (c, r),
                _ => (1011, "no socket"),
            });
        let att = Attachment {
            kind: Kind::Room,
            sock: String::new(),
            stream: String::new(),
            aid: aid.to_string(),
            peer,
            rooms: Vec::new(),
            site: None,
            held: None,
            pass: None,
            announce: false,
            creds,
        };
        let out = self.accept(inst, opened, att);
        if held {
            self.schedule(inst).await;
        }
        out
    }

    /// The socket a response of the router opened, if it opened one: what
    /// it carries (or the close it opened with) and its attachment.
    #[allow(clippy::type_complexity)]
    fn opened(
        res: &mut axum::http::Response<axum::body::Body>,
    ) -> Option<(
        std::result::Result<(Carried, Vec<String>), (u16, &'static str)>,
        Attachment,
    )> {
        let att = |kind, aid: String, peer: String, creds| Attachment {
            kind,
            sock: String::new(),
            stream: String::new(),
            aid,
            peer,
            rooms: Vec::new(),
            site: None,
            held: None,
            pass: None,
            announce: false,
            creds,
        };
        let ext = res.extensions_mut();
        if let Some((conn, creds)) = ext
            .remove::<SocketStream>()
            .and_then(|s| s.0.lock().unwrap_or_else(|e| e.into_inner()).take())
        {
            return Some((
                Ok((Carried::Stream(Box::new(conn)), Vec::new())),
                att(Kind::Stream, String::new(), String::new(), creds),
            ));
        }
        if let Some((opened, creds)) = ext
            .remove::<LiveOpened>()
            .and_then(|s| s.0.lock().unwrap_or_else(|e| e.into_inner()).take())
        {
            let aid = match &opened {
                Ok((l, _)) => l.artifact().to_string(),
                Err(_) => String::new(),
            };
            let carried = match opened {
                Ok((l, welcome)) => Ok((Carried::Live(Box::new(l)), vec![welcome])),
                Err(LiveStep::Close(c, r)) => Err((c, r)),
                Err(LiveStep::Send(_)) => Err((1011, "no socket")),
            };
            return Some((carried, att(Kind::Live, aid, String::new(), creds)));
        }
        if let Some((opened, peer, creds)) = ext
            .remove::<RoomOpened>()
            .and_then(|s| s.0.lock().unwrap_or_else(|e| e.into_inner()).take())
        {
            let (aid, site) = match &opened {
                Ok((r, _)) => (r.artifact().to_string(), r.site().cloned()),
                Err(_) => (String::new(), None),
            };
            let carried = match opened {
                Ok((r, first)) => Ok((Carried::Room(Box::new(r)), first)),
                Err(RoomStep::Close(c, r)) => Err((c, r)),
                Err(_) => Err((1011, "no socket")),
            };
            let att = Attachment {
                site,
                ..att(Kind::Room, aid, peer, creds)
            };
            return Some((carried, att));
        }
        None
    }

    /// The test routes, with `CLAX_TEST_ROUTES` = `1` and the token (else
    /// `None`: the router answers the path, a 404):
    ///
    /// - `POST /_worker/hibernate` drops the server and builds it again on
    ///   the same storage, as a wake from hibernation does, keeping the
    ///   sockets;
    /// - `GET /_worker/alarm[?artifact=<ID>]`: `{alarm, now, bot,
    ///   views_pending}`, the time the object's alarm is set for (ms,
    ///   `null` with none), the object's time, when ClaxBot's driver wants
    ///   the alarm (`null`: never), and how many page views of the artifact
    ///   are not yet written (0 without one);
    /// - `GET` and `POST /_worker/sandbox`: the ClaxBot sandbox's
    ///   conformance cases against the Worker Loader sandbox, run on this
    ///   object (`crate::sandbox::checks`);
    /// - `GET /_worker/app-data?artifact=<ID>&path=<doc path>`: where the
    ///   artifact's documents are: `{instance_docs, moved, object_store,
    ///   object_doc, old_sealed, old_store, pass_done}`, the documents the
    ///   instance's database still holds for it, where the move into its
    ///   object stands (`owed`, `imported` or `moved`,
    ///   `crate::app_docs::Move`), whether its object holds a store, the
    ///   document at `path` there (read from the object directly, not
    ///   through the move), whether its old object (`crate::app_data`) was
    ///   handed over and still holds a store, and whether the pass over
    ///   every clax's documents is done (`crate::app_docs::pass`);
    /// - `GET /_worker/access?artifact=<ID>`: where the clax's access record
    ///   stands: `{instance: {moved, version, shares, link, listed, world},
    ///   shell}`, the instance's rows and the record its shell object holds
    ///   (`null` with none), read from the object directly; `POST` there
    ///   erases the shell object's record and forgets the move, as for a
    ///   clax whose copy went to its server before its record moved;
    /// - `GET /_worker/requests`: `{requests, seen, site_copies,
    ///   site_copies_asked, from_claxen: {handed, docs, views, pulls, rooms,
    ///   sessions, moves, drafts, engaged}}`, the
    ///   requests the object took since it was made (this route's aside; the
    ///   claxen's calls and the Worker's among them) and what the latest
    ///   were (`<method> <host><path>`), where the claxen's
    ///   copies stand ([`Host::site_copies`]), how often the Worker asked
    ///   that, and the calls the claxen's own servers made of it by kind
    ///   (`crate::clax`);
    /// - `POST` and `GET /_worker/threads?artifact=<ID>`: a clax's threads
    ///   moved to its shell object now, and where they stand
    ///   ([`Host::threads_probe`]);
    /// - with `CLAX_TEST_WEB` = `1` too, `POST /_worker/web-fixtures` and
    ///   `GET /_worker/web-fixtures` ([`InstanceDo::web_fixtures`]).
    ///
    /// On a site host they are the site's paths, as every path is.
    async fn test_route(
        &self,
        inst: &Rc<Instance>,
        req: &axum::http::Request<axum::body::Body>,
    ) -> Option<Result<Response>> {
        let path = req.uri().path();
        if !matches!(
            path,
            "/_worker/hibernate"
                | "/_worker/alarm"
                | "/_worker/app-data"
                | "/_worker/access"
                | "/_worker/threads"
                | "/_worker/sandbox"
                | REQUESTS_PATH
        ) || var(&self.env, "CLAX_TEST_ROUTES") != "1"
        {
            return None;
        }
        let host = req
            .headers()
            .get(axum::http::header::HOST)
            .and_then(|h| h.to_str().ok())
            .unwrap_or("");
        if inst.app.sites().target(host).is_some() {
            return None;
        }
        if !clax_http::auth::has_token(req.headers(), &inst.app.token) {
            return Some(Response::error("the token is required", 401));
        }
        if path == "/_worker/app-data" {
            return Some(
                self.app_data_probe(inst, req.uri().query().unwrap_or(""))
                    .await,
            );
        }
        if path == "/_worker/access" && req.method() == axum::http::Method::POST {
            return Some(self.unmove(inst, req.uri().query().unwrap_or("")).await);
        }
        if path == "/_worker/access" {
            return Some(
                self.access_probe(inst, req.uri().query().unwrap_or(""))
                    .await,
            );
        }
        if path == "/_worker/threads" {
            return Some(self.threads_probe(inst, req).await);
        }
        if path == REQUESTS_PATH {
            let copies = match self.site_copies(inst).await {
                Ok(v) => v,
                Err(e) => return Some(Response::error(format!("{e}"), 500)),
            };
            let [
                handed,
                docs,
                views,
                pulls,
                rooms,
                sessions,
                moves,
                drafts,
                engaged,
            ] = self.from_claxen.get();
            return Some(Response::from_json(&serde_json::json!({
                "requests": self.served.get(),
                "seen": self.seen.borrow().iter().collect::<Vec<_>>(),
                "site_copies": copies,
                "site_copies_asked": self.asked.get(),
                "from_claxen": {"handed": handed, "docs": docs, "views": views, "pulls": pulls, "rooms": rooms, "sessions": sessions, "moves": moves, "drafts": drafts, "engaged": engaged},
            })));
        }
        if path == "/_worker/sandbox" {
            #[cfg(target_arch = "wasm32")]
            {
                let query = req.uri().query().unwrap_or_default().to_string();
                return crate::sandbox::checks::route(
                    &self.env,
                    path,
                    req.method().as_str(),
                    &query,
                )
                .await;
            }
            #[cfg(not(target_arch = "wasm32"))]
            return None;
        }
        if path == "/_worker/alarm" {
            let alarm = match self.state.storage().get_alarm().await {
                Ok(at) => at,
                Err(e) => return Some(Err(e)),
            };
            let now = now_ms();
            // When ClaxBot's driver wants the alarm (ms), `null` for never.
            let bot = inst.bot.as_ref().and_then(|b| b.due(now)).map(|t| t as i64);
            let aid = req
                .uri()
                .query()
                .unwrap_or_default()
                .split('&')
                .find_map(|kv| kv.strip_prefix("artifact="))
                .unwrap_or_default();
            let views_pending: u64 = inst
                .app
                .analytics
                .pending(aid)
                .iter()
                .map(|(_, sums)| sums.views)
                .sum();
            return Some(Response::from_json(&serde_json::json!({
                "alarm": alarm,
                "now": now as i64,
                "bot": bot,
                "views_pending": views_pending,
            })));
        }
        // What a wake finds: only what storage kept.
        inst.keep(&self.state);
        let old = self.inner.replace(Err("rebuilding".into()));
        // The old sockets' carriers go with the old server, sockets kept.
        if let Ok(old) = old {
            old.sockets.borrow_mut().clear();
        }
        let fresh = match Instance::build(
            self.role,
            &self.state,
            &self.env,
            &self.content,
            &self.apps,
            self.docs.as_ref(),
        ) {
            Ok(i) => i,
            Err(e) => return Some(Response::error(e.to_string(), 500)),
        };
        let _ = self.inner.replace(Ok(fresh));
        self.revived.set(false);
        Some(Response::ok("rebuilt"))
    }

    /// `/_worker/threads?artifact=<ID>` (the test routes): `POST` moves the
    /// clax's threads to its shell object now, as a pass would once
    /// `clax_store::thread_rows::UNMOVED` lists nothing
    /// (`clax_http::thread_host::MovingThreads::move_threads_for_test`),
    /// answering 409 `threads_not_movable` for one the instance keeps;
    /// `GET` answers `{state, held}`: where its threads stand at the
    /// instance (`null`, `moving` or `moved`), and whether its shell object
    /// holds a thread store (none before a move, nor once the clax was
    /// deleted and its shell object erased).
    async fn threads_probe(
        &self,
        inst: &Rc<Instance>,
        req: &axum::http::Request<axum::body::Body>,
    ) -> Result<Response> {
        let aid = req
            .uri()
            .query()
            .unwrap_or_default()
            .split('&')
            .find_map(|kv| kv.strip_prefix("artifact="))
            .and_then(|a| clax_core::ArtifactId::parse(a).ok());
        let Some(aid) = aid else {
            return Response::error("no artifact", 400);
        };
        if req.method() == axum::http::Method::POST {
            return match inst.app.threads.move_threads_for_test(&aid).await {
                Ok(()) => Response::ok("moved"),
                Err(clax_core::CoreError::NotFound) => Response::error("no such clax", 404),
                Err(e @ clax_core::CoreError::Invalid { .. }) => {
                    Response::error(format!("{e}"), 409)
                }
                Err(e) => Response::error(format!("{e}"), 500),
            };
        }
        let id = aid.clone();
        let state = match inst
            .app
            .store
            .call(move |st| st.threads_move_state(&id))
            .await
        {
            Ok(state) => state,
            Err(e) => return Response::error(format!("{e}"), 500),
        };
        use clax_http::thread_host::ThreadHost;
        let held = match inst.app.threads.host().holds(&aid).await {
            Ok(held) => held,
            Err(e) => return Response::error(format!("{e}"), 500),
        };
        Response::from_json(&serde_json::json!({
            "state": state.map(|s| match s {
                clax_store::thread_rows::MoveState::Moving => "moving",
                clax_store::thread_rows::MoveState::Moved => "moved",
            }),
            "held": held,
        }))
    }

    /// The test mode's web fixtures (`Instance::test_web`; else `req` is
    /// given back, and the router answers it), with the token:
    ///
    /// - `POST /_worker/web-fixtures {searches, pages}`
    ///   (`clax_bot::FakeWebSource::from_fixtures`' shape) scripts ClaxBot's
    ///   web source, replacing what it had, and keeps the fixtures in the
    ///   object's storage for the instances after a restart: `{ok: true}`,
    ///   or 400 naming what is not a fixture;
    /// - `GET /_worker/web-fixtures`: `{calls: [[op, query or URL]]}`, the
    ///   source's calls since this instance loaded its fixtures.
    async fn web_fixtures(
        &self,
        inst: &Rc<Instance>,
        req: axum::http::Request<axum::body::Body>,
    ) -> std::result::Result<Result<Response>, axum::http::Request<axum::body::Body>> {
        let Some(web) = inst.test_web.clone() else {
            return Err(req);
        };
        let host = req
            .headers()
            .get(axum::http::header::HOST)
            .and_then(|h| h.to_str().ok())
            .unwrap_or("");
        if req.uri().path() != "/_worker/web-fixtures" || inst.app.sites().target(host).is_some() {
            return Err(req);
        }
        if !clax_http::auth::has_token(req.headers(), &inst.app.token) {
            return Ok(Response::error("the token is required", 401));
        }
        if req.method() == axum::http::Method::GET {
            return Ok(Response::from_json(
                &serde_json::json!({ "calls": web.calls() }),
            ));
        }
        if req.method() != axum::http::Method::POST {
            return Ok(Response::error("GET or POST", 405));
        }
        let body = match axum::body::to_bytes(req.into_body(), MAX_BODY).await {
            Ok(b) => b,
            Err(e) => return Ok(Response::error(format!("{e}"), 400)),
        };
        let v: serde_json::Value = match serde_json::from_slice(&body) {
            Ok(v) => v,
            Err(e) => return Ok(Response::error(format!("not JSON: {e}"), 400)),
        };
        let fake = match clax_bot::FakeWebSource::from_fixtures(&v) {
            Ok(f) => f,
            Err(e) => return Ok(Response::error(e, 400)),
        };
        // Kept first: the source answers only what a restart would load.
        if let Err(e) = kv_put(&self.state, WEB_FIXTURES_KEY, &v.to_string()) {
            return Ok(Err(e));
        }
        web.replace(fake);
        Ok(Response::from_json(&serde_json::json!({ "ok": true })))
    }

    /// `POST /_internal/clax-shell/record` (`crate::shell`): a clax's
    /// record its shell object sent, taken when its version is larger than
    /// the rows'; `{taken}`, 400 for a body that is no record, 404 for a
    /// clax that is missing or deleted, 503 when it was not taken in.
    async fn take_record(&self, inst: &Rc<Instance>, mut req: Request) -> Result<Response> {
        let sent: crate::shell::Sent = match req.json().await {
            Ok(s) => s,
            Err(e) => return Response::error(format!("{e}"), 400),
        };
        let Ok(aid) = clax_core::ArtifactId::parse(&sent.artifact) else {
            return Response::error("not an artifact ID", 400);
        };
        // A clax that is gone: its shell object erases itself.
        let id = aid.clone();
        if let Err(clax_core::CoreError::NotFound) =
            inst.app.store.call(move |st| st.access_state(&id)).await
        {
            return Response::error("no such clax", 404);
        }
        match clax_http::access_host::take_replica(&inst.app, &aid, &sent.replica).await {
            Ok(taken) => Response::from_json(&serde_json::json!({ "taken": taken })),
            Err(clax_core::CoreError::Invalid { message, .. }) => Response::error(message, 400),
            Err(e) => Response::error(format!("{e}"), 503),
        }
    }

    /// `POST /_internal/clax-shell/threads-move` (`crate::shell`): a shell
    /// object's ask to move its clax's threads to it
    /// (`clax_http::thread_host::MovingThreads::move_threads`): 200 once
    /// they are there, 404 for a clax the instance does not hold, 409 when
    /// they stay here (`threads_not_movable`), 400 for a body that is no
    /// ask, 503 for another failure.
    async fn move_threads(&self, inst: &Rc<Instance>, mut req: Request) -> Result<Response> {
        #[derive(serde::Deserialize)]
        struct Move {
            artifact: String,
        }
        let asked: Move = match req.json().await {
            Ok(c) => c,
            Err(e) => return Response::error(format!("{e}"), 400),
        };
        let Ok(aid) = clax_core::ArtifactId::parse(&asked.artifact) else {
            return Response::error("not an artifact ID", 400);
        };
        match inst.app.threads.move_threads(&aid).await {
            Ok(()) => Response::ok("moved"),
            Err(clax_core::CoreError::NotFound) => Response::error("no such clax", 404),
            Err(clax_core::CoreError::Invalid {
                code: "threads_not_movable",
                message,
            }) => Response::error(message, 409),
            Err(e) => Response::error(format!("{e}"), 503),
        }
    }

    /// `POST /_internal/clax-shell/threads-wrote` (`crate::shell`): a
    /// shell object's thread store wrote its clax's threads; the instance
    /// applies the store's outbox now and tells the sessions whose
    /// deliveries it changed (`clax_http::thread_host::MovingThreads::take_outbox`).
    async fn take_thread_outbox(&self, inst: &Rc<Instance>, mut req: Request) -> Result<Response> {
        #[derive(serde::Deserialize)]
        struct Wrote {
            artifact: String,
        }
        let told: Wrote = match req.json().await {
            Ok(c) => c,
            Err(e) => return Response::error(format!("{e}"), 400),
        };
        let Ok(aid) = clax_core::ArtifactId::parse(&told.artifact) else {
            return Response::error("not an artifact ID", 400);
        };
        match inst.app.threads.take_outbox(&aid).await {
            Ok(touched) => {
                let ctx = inst.app.feedback_ctx();
                let applied = inst
                    .app
                    .store_call(move |st| {
                        clax_realtime::feedback::apply(&ctx, st, &touched);
                        Ok(())
                    })
                    .await;
                match applied {
                    Ok(()) => Response::ok("taken"),
                    Err(e) => Response::error(format!("{e:?}"), 503),
                }
            }
            Err(e) => Response::error(format!("{e}"), 503),
        }
    }

    /// `POST /_internal/clax-shell/first-pass` (`crate::shell`): a shell
    /// object's server's request to record a session's first pass at its
    /// clax (`clax_http::access_notices::FirstPass`), answered with
    /// `clax_http::access_notices::WireRecorded`; 400 for a body that is
    /// no request, 404 for a missing or deleted clax or no such person,
    /// 503 for another failure.
    async fn record_first_pass(&self, inst: &Rc<Instance>, mut req: Request) -> Result<Response> {
        let call: clax_http::access_notices::FirstPass = match req.json().await {
            Ok(c) => c,
            Err(e) => return Response::error(format!("{e}"), 400),
        };
        match clax_http::access_notices::record_first_pass(&inst.app, call).await {
            Ok(answer) => Response::from_json(&answer),
            Err(clax_core::CoreError::Invalid { message, .. }) => Response::error(message, 400),
            Err(clax_core::CoreError::NotFound) => Response::error("not found", 404),
            Err(e) => Response::error(format!("{e}"), 503),
        }
    }

    /// `POST /_worker/access?artifact=<ID>` (see [`InstanceDo::test_route`]).
    async fn unmove(&self, inst: &Rc<Instance>, query: &str) -> Result<Response> {
        let url = worker::Url::parse(&format!("http://probe/?{query}")).map_err(rust_err)?;
        let arg = url
            .query_pairs()
            .find(|(k, _)| k == "artifact")
            .map(|(_, v)| v.into_owned())
            .unwrap_or_default();
        let Ok(aid) = clax_core::ArtifactId::parse(&arg) else {
            return Response::error("not an artifact ID", 400);
        };
        match inst.app.access.erase(&aid).await {
            Ok(()) => Response::ok("unmoved"),
            Err(e) => Response::error(format!("{e}"), 500),
        }
    }

    /// `GET /_worker/access?artifact=<ID>` (see [`InstanceDo::test_route`]).
    async fn access_probe(&self, inst: &Rc<Instance>, query: &str) -> Result<Response> {
        use clax_http::access_host::{AccessHost, AccessOp};
        let url = worker::Url::parse(&format!("http://probe/?{query}")).map_err(rust_err)?;
        let arg = url
            .query_pairs()
            .find(|(k, _)| k == "artifact")
            .map(|(_, v)| v.into_owned())
            .unwrap_or_default();
        let Ok(aid) = clax_core::ArtifactId::parse(&arg) else {
            return Response::error("not an artifact ID", 400);
        };
        let id = aid.clone();
        let rows = inst
            .app
            .store
            .call(move |st| {
                let state = st.access_state(&id)?;
                let access = st
                    .clax_access(id.as_str())?
                    .ok_or(clax_core::CoreError::NotFound)?;
                let listed = st.link_listed(id.as_str())?;
                Ok((state, access, listed))
            })
            .await;
        let (state, access, listed) = match rows {
            Ok(r) => r,
            Err(e) => return Response::error(format!("{e}"), 500),
        };
        let mut shares: Vec<_> = (access.shares.iter())
            .map(|s| (s.public_id.clone(), s.access.as_str().to_string()))
            .collect();
        shares.sort();
        let direct = crate::shell::WorkerAccess::new(self.env.clone());
        let shell = match direct.call(&aid, AccessOp::Record).await {
            Ok(r) => serde_json::to_value(r.replica).map_err(rust_err)?,
            Err(clax_core::CoreError::NotFound) => serde_json::Value::Null,
            Err(e) => return Response::error(format!("{e}"), 500),
        };
        Response::from_json(&serde_json::json!({
            "instance": {
                "moved": state.moved,
                "version": state.version,
                "shares": shares,
                "link": access.link.map(|l| l.as_str()),
                "listed": listed,
                "world": access.world,
            },
            "shell": shell,
        }))
    }

    /// `GET /_worker/app-data` (see [`InstanceDo::test_route`]).
    async fn app_data_probe(&self, inst: &Rc<Instance>, query: &str) -> Result<Response> {
        let url = worker::Url::parse(&format!("http://probe/?{query}")).map_err(rust_err)?;
        let arg = |name: &str| {
            url.query_pairs()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.into_owned())
                .unwrap_or_default()
        };
        let Ok(aid) = clax_core::ArtifactId::parse(&arg("artifact")) else {
            return Response::error("not an artifact ID", 400);
        };
        let id = aid.clone();
        let instance_docs = match inst.app.store.call(move |st| st.export_app_data(&id)).await {
            Ok(rows) => rows.docs.len(),
            Err(e) => return Response::error(format!("{e}"), 500),
        };
        let body = serde_json::json!({ "path": arg("path") }).to_string();
        let mut init = worker::RequestInit::new();
        init.with_method(worker::Method::Post)
            .with_body(Some(JsValue::from_str(&body)));
        let call = Request::new_with_init(
            &format!(
                "http://{}{}",
                crate::clax::CLAX_INTERNAL,
                crate::clax::DOCS_PROBE_PATH
            ),
            &init,
        )?;
        let stub = self
            .env
            .durable_object(crate::clax::CLAX_BINDING)?
            .get_by_name(aid.as_str())?;
        let mut res = stub.fetch_with_request(call).await?;
        // An erased object (its artifact deleted) holds nothing.
        let here: serde_json::Value = match res.status_code() {
            200 => res.json().await?,
            404 => serde_json::json!({ "moved": null, "store": false, "doc": null }),
            _ => {
                let text = res.text().await.unwrap_or_default();
                return Response::error(format!("the clax's object answered: {text}"), 500);
            }
        };
        let old = crate::app_data::WorkerOldDocs::new(self.env.clone())
            .probe(&aid)
            .await?;
        let pass_done = crate::app_docs::PassAt::of(
            kv_peek(&self.state, crate::app_docs::DOCS_PASS_KEY)?.as_deref(),
        ) == crate::app_docs::PassAt::Done;
        Response::from_json(&serde_json::json!({
            "instance_docs": instance_docs,
            "moved": here["moved"],
            "object_store": here["store"],
            "object_doc": here["doc"],
            "old_sealed": old["sealed"],
            "old_store": old["store"],
            "pass_done": pass_done,
        }))
    }
}

impl DurableObject for InstanceDo {
    fn new(state: State, env: Env) -> Self {
        InstanceDo {
            host: Host::new(Role::Instance, state, env),
        }
    }

    async fn fetch(&self, req: Request) -> Result<Response> {
        self.host.fetch(req).await
    }

    async fn websocket_message(
        &self,
        ws: WebSocket,
        message: WebSocketIncomingMessage,
    ) -> Result<()> {
        self.host.websocket_message(ws, message).await
    }

    async fn websocket_close(
        &self,
        ws: WebSocket,
        code: usize,
        reason: String,
        clean: bool,
    ) -> Result<()> {
        self.host.websocket_close(ws, code, reason, clean).await
    }

    async fn websocket_error(&self, ws: WebSocket, error: worker::Error) -> Result<()> {
        self.host.websocket_error(ws, error).await
    }

    async fn alarm(&self) -> Result<Response> {
        self.host.alarm().await
    }
}

impl Host {
    /// An object of `role` on `state` (see the module docs' Roles).
    pub(crate) fn new(role: Role, state: State, env: Env) -> Host {
        crate::log::init();
        // The runtime answers the shell's keep-alive without waking us.
        if let Ok(pair) = worker::worker_sys::WebSocketRequestResponsePair::new("ping", "pong") {
            state.set_websocket_auto_response(&pair);
        }
        let content = content_store(&env).map_err(|e| e.to_string());
        // A clax's object builds its server only once it holds a copy: one
        // with none opens no database and writes nothing.
        let artifact = match role {
            Role::Instance => None,
            Role::Artifact | Role::Shell => {
                kv_peek(&state, crate::clax::ARTIFACT_KEY).ok().flatten()
            }
        };
        // An erase keeps that it was one, and nothing else.
        let erased = role.of_a_clax()
            && kv_peek(&state, crate::clax::ERASED_KEY)
                .ok()
                .flatten()
                .is_some();
        let apps = crate::clax::object_apps(&state);
        let docs =
            (role == Role::Artifact).then(|| Rc::new(crate::clax::object_docs(&state, &env)));
        let inner = if role.of_a_clax() && artifact.is_none() {
            Err(crate::clax::NO_COPY.to_string())
        } else {
            Instance::build(role, &state, &env, &content, &apps, docs.as_ref())
                .map_err(|e| e.to_string())
        };
        Host {
            role,
            state,
            env,
            content,
            inner: RefCell::new(inner),
            revived: Cell::new(false),
            alarm: Rc::new(Cell::new(None)),
            wrote: Cell::new(false),
            last_optimize: Cell::new(now_ms()),
            prune_more: Cell::new(false),
            last_catalog_try: Cell::new(f64::NEG_INFINITY),
            bodies: BodyBudget::default(),
            artifact: RefCell::new(artifact),
            erased: Cell::new(erased),
            served: Cell::new(0),
            seen: RefCell::default(),
            from_claxen: Cell::new([0; 9]),
            asked: Cell::new(0),
            pulling: RefCell::new(None),
            refused: Cell::new(false),
            sync_complete: Cell::new(false),
            absent: RefCell::new(None),
            outbox: Rc::default(),
            apps,
            docs,
        }
    }

    /// Every request, in either role; with `CLAX_TEST_ROUTES` = `1` each
    /// answer names the role that served it (`x-clax-served-by`) and the
    /// object (`x-clax-object`, its ID).
    pub(crate) async fn fetch(&self, req: Request) -> Result<Response> {
        if req.path() != REQUESTS_PATH {
            self.served.set(self.served.get() + 1);
            if var(&self.env, "CLAX_TEST_ROUTES") == "1" {
                let url = req.url()?;
                let mut seen = self.seen.borrow_mut();
                if seen.len() == SEEN_KEPT {
                    seen.pop_front();
                }
                seen.push_back(format!(
                    "{} {}{}",
                    req.method(),
                    url.host_str().unwrap_or(""),
                    url.path()
                ));
            }
        }
        let mut res = match self.role {
            Role::Instance => self.serve(req).await?,
            Role::Artifact | Role::Shell => self.serve_clax(req).await?,
        };
        if self.role.of_a_clax() && self.sync_complete.get() && res.status_code() != 101 {
            // For the Worker, which remembers it ([`crate::SyncComplete`]).
            let _ = res
                .headers_mut()
                .set(crate::clax::SYNC_COMPLETE_HEADER, "1");
        }
        if var(&self.env, "CLAX_TEST_ROUTES") == "1" && res.status_code() != 101 {
            let h = res.headers_mut();
            let _ = h.set("x-clax-served-by", self.role.name());
            let _ = h.set("x-clax-object", &self.state.id().to_string());
        }
        Ok(res)
    }

    /// A request to the instance's object.
    async fn serve(&self, mut req: Request) -> Result<Response> {
        let inst = match self.instance() {
            Ok(i) => i,
            Err(e) => return Response::error(format!("the instance could not start: {e}"), 500),
        };
        let url = req.url()?;
        if url.host_str() == Some(crate::INSTANCE_INTERNAL) {
            if url.path() == WORKER_FACTS_PATH {
                self.asked.set(self.asked.get() + 1);
                let copies = match self.site_copies(&inst).await {
                    Ok(v) => v,
                    Err(e) => return Response::error(format!("{e}"), 503),
                };
                // The instance's visitor keys, for the Worker's isolate's
                // memory alone (`clax_http::clax_visitors`).
                return Response::from_json(&serde_json::json!({
                    "complete": !copies["complete_at"].is_null(),
                    "owner_token_sha256": clax_core::secret::sha256_hex(&inst.app.token),
                    "visitor_keys": inst.app.visitor_keys(),
                    "visitor_cookie": clax_http::site_access::visitor_cookie_name(
                        clax_http::site_access::secure(&inst.app),
                    ),
                }));
            }
            if url.path() == SITE_COPIES_PATH {
                return match self.site_copies(&inst).await {
                    Ok(v) => Response::from_json(&v),
                    Err(e) => Response::error(format!("{e}"), 503),
                };
            }
            if url.path() == crate::shell::FIRST_PASS_PATH {
                return self.record_first_pass(&inst, req).await;
            }
            if url.path() == crate::shell::THREADS_MOVE_PATH {
                return self.move_threads(&inst, req).await;
            }
            if url.path() == crate::shell::THREADS_WROTE_PATH {
                let out = self.take_thread_outbox(&inst, req).await;
                self.flush(&inst).await;
                self.schedule(&inst).await;
                return out;
            }
            if url.path() == crate::shell::RECORD_PATH {
                let out = self.take_record(&inst, req).await;
                self.flush(&inst).await;
                self.schedule(&inst).await;
                return out;
            }
            if url.path().starts_with(crate::clax::FROM_CLAX_PREFIX) {
                return self.answer_clax(&inst, &url, req).await;
            }
            if url.path() == "/_internal/reach" {
                let call: ReachCall = match req.json().await {
                    Ok(c) => c,
                    Err(e) => return Response::error(format!("{e}"), 400),
                };
                return self.owner_reaches(&inst, call).await;
            }
            if url.path() != "/_internal/pushed" {
                return Response::error("Not found", 404);
            }
            let call: PushedCall = match req.json().await {
                Ok(c) => c,
                Err(e) => return Response::error(format!("{e}"), 400),
            };
            let out = self.record_pushes(&inst, call).await;
            self.flush(&inst).await;
            self.schedule(&inst).await;
            return out;
        }
        let mut hold = self.bodies.hold();
        let req = match http_request(req, &mut hold).await? {
            Ok(r) => r,
            Err(refused) => return Ok(refused),
        };
        let req = match self.web_fixtures(&inst, req).await {
            Ok(res) => return res,
            Err(req) => req,
        };
        if let Some(res) = self.test_route(&inst, &req).await {
            return res;
        }
        self.revive(&inst).await;
        if !matches!(
            *req.method(),
            axum::http::Method::GET | axum::http::Method::HEAD
        ) {
            self.wrote.set(true);
        }
        // Where the events stand before the request: its flush catches up
        // on what changed from here alone.
        let mark = inst.sync.as_ref().map(|s| s.mark(&inst.app));
        let mut res = inst.router.clone().call(req).await.map_err(rust_err)?;
        inst.start_wanted_web_check();
        if let Some(bot) = &inst.bot {
            bot.take_wakes(now_ms());
        }
        // Before the answer leaves: the claxen's own servers take what this
        // request changed, so the next site request after it sees it.
        if let (Some(sync), Some(mark)) = (&inst.sync, mark) {
            sync.flush_since(&inst.app, mark).await;
        }
        let out = match Self::opened(&mut res) {
            Some((carried, att)) => self.accept(&inst, carried, att),
            None => {
                inst.settle().await;
                Response::try_from(res)
            }
        };
        self.schedule(&inst).await;
        out
    }

    /// A site request to a clax's object (`crate::clax`): the router's
    /// answer, with no test route, no request's write noted for a planner
    /// refresh and no sync.
    pub(crate) async fn serve_site(&self, req: Request) -> Result<Response> {
        let inst = match self.instance() {
            Ok(i) => i,
            Err(e) => return Response::error(format!("the clax could not start: {e}"), 500),
        };
        let mut hold = self.bodies.hold();
        let mut req = match http_request(req, &mut hold).await? {
            Ok(r) => r,
            Err(refused) => return Ok(refused),
        };
        crate::clax::as_owner(&mut req, &inst.app.token);
        crate::clax::told_visitor(&mut req);
        self.revive(&inst).await;
        let mut res = inst.router.clone().call(req).await.map_err(rust_err)?;
        // The instance hears what the page's request changed of its
        // documents (`crate::clax`), kept first, sent after the answer
        // leaves: the answer never waits for it.
        self.tell_instance_soon(&inst);
        // Its people's engagement, when the request changed it, before the
        // answer leaves (`crate::clax::Host::tell_engagement`).
        self.tell_engagement(&inst).await;
        let out = match Self::opened(&mut res) {
            Some((carried, att)) => self.accept(&inst, carried, att),
            None => {
                inst.settle().await;
                Response::try_from(res)
            }
        };
        self.schedule(&inst).await;
        out
    }

    /// Sends the claxen's own servers what the instance's changes made due
    /// (`clax_http::site_host::SiteSync::flush`); nothing in the artifact role.
    pub(crate) async fn flush(&self, inst: &Instance) {
        if let Some(sync) = &inst.sync {
            sync.flush(&inst.app).await;
        }
    }

    pub(crate) async fn websocket_message(
        &self,
        ws: WebSocket,
        message: WebSocketIncomingMessage,
    ) -> Result<()> {
        let Ok(inst) = self.instance() else {
            return Ok(());
        };
        self.revive(&inst).await;
        let text = match &message {
            WebSocketIncomingMessage::String(t) => Some(t.as_str()),
            WebSocketIncomingMessage::Binary(_) => None,
        };
        let att = ws.deserialize_attachment::<Attachment>().ok().flatten();
        // What was published before this message is acted on first, as the
        // daemon's socket does (`RoomSocket::offer`): a right lost while the
        // message was queued closes the socket, and a change that asks a
        // check holds it from then on, this message kept in order with any
        // that arrive while the check awaits the shell object (the input
        // gate opens meanwhile); the settle after checks it.
        if let (Some(t), Some(mut att)) = (text, att) {
            self.on_text(&inst, &ws, &mut att, t);
        }
        inst.settle().await;
        self.flush(&inst).await;
        self.schedule(&inst).await;
        Ok(())
    }

    pub(crate) async fn websocket_close(
        &self,
        ws: WebSocket,
        _code: usize,
        _reason: String,
        _clean: bool,
    ) -> Result<()> {
        self.forget(&ws).await;
        let _ = ws.close(Some(1000), Some("closed"));
        Ok(())
    }

    pub(crate) async fn websocket_error(&self, ws: WebSocket, _error: worker::Error) -> Result<()> {
        self.forget(&ws).await;
        Ok(())
    }

    /// One step of the pass moving each clax's documents into its object
    /// (`crate::app_docs::pass`), its place kept in the instance's storage
    /// ([`crate::app_docs::DOCS_PASS_KEY`]).
    async fn docs_pass(&self, inst: &Rc<Instance>) {
        let at = match kv_get(&self.state, crate::app_docs::DOCS_PASS_KEY) {
            Ok(v) => crate::app_docs::PassAt::of(v.as_deref()),
            Err(e) => {
                worker::console_warn!("where the documents' pass stands was not read: {e}");
                inst.docs_passed.set(true);
                return;
            }
        };
        let (keep, _) = crate::app_docs::pass(
            &inst.app.store,
            &*inst.app.app_data,
            &at,
            pass_batch(&self.env),
        )
        .await;
        match keep {
            // Stalled: asked again by the next server.
            None => inst.docs_passed.set(true),
            Some(next) => {
                let value = match &next {
                    crate::app_docs::PassAt::Done => crate::app_docs::PASS_DONE.to_string(),
                    crate::app_docs::PassAt::After(a) => a.clone().unwrap_or_default(),
                };
                if let Err(e) = kv_put(&self.state, crate::app_docs::DOCS_PASS_KEY, &value) {
                    worker::console_warn!("where the documents' pass stands was not kept: {e}");
                }
                if next == crate::app_docs::PassAt::Done {
                    inst.docs_passed.set(true);
                }
            }
        }
    }

    pub(crate) async fn alarm(&self) -> Result<Response> {
        // The alarm that woke us is spent.
        self.alarm.set(Some(None));
        let Ok(inst) = self.instance() else {
            return Response::ok("");
        };
        self.revive(&inst).await;
        if self.role.of_a_clax() {
            // What its own state needs alone: the in-memory sweeps, then
            // what waits for the instance (its views' sums among them).
            inst.app.sweep().await;
            self.tell_instance(&inst, true).await;
            inst.recheck_held().await;
            self.schedule(&inst).await;
            return Response::ok("");
        }
        self.timed_work(&inst).await;
        self.flush(&inst).await;
        if let Some(sync) = &inst.sync {
            sync.pass(&inst.app, pass_batch(&self.env)).await;
            // What became due while the pass held an artifact's send.
            sync.flush(&inst.app).await;
        }
        if !inst.access_passed.get()
            && clax_http::access_host::pass(&inst.app, pass_batch(&self.env)).await <= Some(0)
        {
            inst.access_passed.set(true);
        }
        if !inst.docs_passed.get() {
            self.docs_pass(&inst).await;
        }
        // The pass over each clax's threads, whenever the store lists
        // something owed (`clax_http::thread_host::next_pass`).
        if clax_http::thread_host::next_pass(&inst.app)
            .await
            .is_some_and(|at| at <= inst.app.store.now_utc())
        {
            clax_http::thread_host::pass(&inst.app, pass_batch(&self.env)).await;
        }
        // The notices owed to the claxen's shell objects, a batch an alarm
        // (`clax_http::access_notices`).
        clax_http::access_notices::send_due(&inst.app, clax_http::access_notices::BATCH).await;
        if let Some(bot) = inst.bot.as_ref().filter(|b| b.is_due(now_ms())) {
            let budget = bot.budget();
            bot.begin();
            // The alarm that follows an invocation ended early.
            self.schedule(&inst).await;
            let beat = bot.resume_after() / 2;
            let drive = bot.drive(budget, now_ms);
            // The instance's own timed work goes on while the runs tick
            // (no other alarm runs before this one ends).
            let timed = async {
                loop {
                    let now = now_ms();
                    let at = self
                        .next_due(&inst)
                        .await
                        .map(|at| at.max(now + MIN_ALARM_MS));
                    let wait = at.map_or(beat, |at| {
                        std::time::Duration::from_millis((at - now).max(0.0) as u64).min(beat)
                    });
                    clax_rt::time::sleep(wait).await;
                    self.timed_work(&inst).await;
                    inst.settle().await;
                    // Keeps the seats, and the alarm RESUME_AFTER ahead.
                    self.schedule(&inst).await;
                }
            };
            futures_util::pin_mut!(drive);
            futures_util::pin_mut!(timed);
            let _ = futures_util::future::select(drive, timed).await;
        }
        inst.start_wanted_web_check();
        inst.settle().await;
        self.schedule(&inst).await;
        // Last: after the runs and with the next alarm already set, so a
        // slow catalog delays neither.
        self.refresh_catalog(&inst).await;
        Response::ok("")
    }
}

impl Host {
    /// The price catalog, once its cache is a day old by the store's clock
    /// (`clax_server::catalog::refresh_if_stale`), tried at most once in
    /// [`CATALOG_RETRY_MS`] and for at most [`CATALOG_DEADLINE`]; a failure
    /// keeps the cache.
    async fn refresh_catalog(&self, inst: &Instance) {
        let now = now_ms();
        if now - self.last_catalog_try.get() < CATALOG_RETRY_MS {
            return;
        }
        self.last_catalog_try.set(now);
        let r = clax_rt::time::timeout(
            CATALOG_DEADLINE,
            clax_server::catalog::refresh_if_stale(&inst.app),
        )
        .await;
        let why = match r {
            Ok(Some(Err(e))) => e.message,
            Err(_) => format!("not done within {} s", CATALOG_DEADLINE.as_secs()),
            Ok(_) => return,
        };
        worker::console_warn!("price catalog refresh failed; kept the cache: {why}");
    }

    /// The instance's timed work that is due (the module docs' Alarm):
    /// the sweep, grants expired, sessions unseen, the planner refresh and
    /// the prune of ended ClaxBot runs.
    async fn timed_work(&self, inst: &Instance) {
        inst.app.sweep().await;
        let now = now_ms();
        let grants_due = inst
            .app
            .store
            .call(|st| st.grants_next_due())
            .await
            .map_or(true, |t| {
                t.is_some_and(|t| t.timestamp_millis() as f64 <= now)
            });
        if grants_due {
            let _ = clax_server::routes::grants::sweep(&inst.app).await;
            // The sessions of grants that expired: their git tokens go
            // before the alarm ends, not from a task an eviction could drop.
            clax_http::git_remotes::settle(&inst.app).await;
        }
        // Agent sessions their clients left (no request for
        // Store::REMOTE_SESSION_IDLE_SECS) end here, as the daemon's
        // reaper ends them.
        let unseen_due = inst.app.next_unseen().await.map_or(true, |t| {
            t.is_some_and(|t| t.timestamp_millis() as f64 <= now)
        });
        if unseen_due {
            let _ = inst.app.reap_unseen().await;
        }
        let wanted = prune_wanted(
            self.wrote.get(),
            self.last_optimize.get(),
            self.prune_more.get(),
            now,
        );
        if wanted.optimize {
            self.last_optimize.set(now);
            self.wrote.set(false);
            let _ = inst.app.store.call(|st| st.optimize()).await;
        }
        if wanted.prune {
            // At the planner refresh's pace (a run's end is a write), and
            // at every alarm while a pass leaves more.
            let more = inst
                .app
                .store
                .call(|st| Ok(prune_pass(st)))
                .await
                .unwrap_or(false);
            self.prune_more.set(more);
        }
    }
}

/// The prune passes one alarm runs: one, bounded in its transactions'
/// writes, which the hosted Worker caps; a pass that leaves more has the
/// next alarm prune again ([`prune_wanted`]).
const PRUNE_PASSES_PER_ALARM: usize = 1;

/// One alarm's prune: [`PRUNE_PASSES_PER_ALARM`] passes of ended ClaxBot
/// runs' journals and drafts past their keep, then as many retention
/// passes of site analytics' daily totals past theirs
/// (`clax_http::analytics::retention`, which an instance with no views,
/// and so no rollover, still needs). Whether either left more; a failure
/// is logged and leaves none.
fn prune_pass(st: &Store) -> bool {
    let runs = match st.prune_ended_runs_while(PRUNE_PASSES_PER_ALARM, None) {
        Ok((p, _)) => p.more,
        Err(e) => {
            tracing::warn!(error = %e, "ClaxBot run prune failed");
            false
        }
    };
    let analytics = match clax_http::analytics::retention(st, PRUNE_PASSES_PER_ALARM) {
        Ok(p) => p.more,
        Err(e) => {
            tracing::warn!(error = %e, "site analytics retention failed");
            false
        }
    };
    runs || analytics
}

/// What the alarm does of the planner refresh and the prune of ended
/// ClaxBot runs ([`prune_wanted`]).
#[derive(Clone, Copy, Debug, PartialEq)]
struct PruneWanted {
    /// The planner refresh is due now.
    optimize: bool,
    /// The prune is due now.
    prune: bool,
    /// When either is next due (ms), with nothing more written: at once
    /// (the alarm's soonest) while the last prune left more.
    next: Option<f64>,
}

/// [`PruneWanted`] at `now` (ms): the planner refresh, and the prune with
/// it, are due [`OPTIMIZE_MS`] after the last once a request that may
/// write was served (`wrote`); the prune is due at every alarm besides
/// while the last pass left more (`more`).
fn prune_wanted(wrote: bool, last_optimize: f64, more: bool, now: f64) -> PruneWanted {
    let optimize = wrote && now - last_optimize >= OPTIMIZE_MS;
    let next = match (more, wrote) {
        (true, _) => Some(now),
        (false, true) => Some(last_optimize + OPTIMIZE_MS),
        (false, false) => None,
    };
    PruneWanted {
        optimize,
        prune: optimize || more,
        next,
    }
}

/// A question whether an artifact lies within the owner's reach (see
/// Pushes).
#[derive(Deserialize)]
struct ReachCall {
    artifact: String,
}

/// A call to record an artifact's pushed commits (see Pushes).
#[derive(Deserialize)]
struct PushedCall {
    artifact: String,
    person: Option<String>,
    session: Option<String>,
}

/// The instance's internal path of where the claxen's copies stand
/// ([`Host::site_copies`]).
pub(crate) const SITE_COPIES_PATH: &str = "/_internal/site-copies";
/// The instance's internal path of what the Worker asks once per isolate
/// (`crate::SyncComplete`): `{complete, owner_token_sha256, visitor_keys,
/// visitor_cookie}`, whether a pass has sent every artifact its copy, the
/// SHA-256 of the owner's token, by which the Worker knows that token on a
/// site host without holding it, and, transitional
/// (`clax_http::clax_visitors`), the instance's visitor keys and the
/// visitor cookie's name, by which the Worker tells a clax's object who an
/// earlier visitor cookie stood for.
pub(crate) const WORKER_FACTS_PATH: &str = "/_internal/worker-facts";

impl Host {
    /// Where the claxen's own sites' copies stand: `{passing, after,
    /// complete_at}`: whether a pass over every artifact runs and the
    /// artifact ID it resumes after, and when a pass first sent every
    /// artifact (`null` before one has).
    async fn site_copies(&self, inst: &Instance) -> clax_core::Result<serde_json::Value> {
        let state = inst.app.store.call(|st| st.clax_sync_state()).await?;
        Ok(serde_json::json!({
            "passing": state.after.is_some(),
            "after": state.after,
            "complete_at": state.complete_at,
        }))
    }

    /// 204 when `call`'s artifact lies within the owner's reach
    /// (`clax_store::Store::reach`: the owner made it), else 404.
    async fn owner_reaches(&self, inst: &Rc<Instance>, call: ReachCall) -> Result<Response> {
        let within = inst
            .app
            .store_call(move |st| {
                Ok(st.reach(&call.artifact, None)? == clax_store::reach::Reach::Within)
            })
            .await;
        match within {
            Ok(true) => Ok(Response::empty()?.with_status(204)),
            Ok(false) => Response::error("Not found", 404),
            Err(e) => Response::error(format!("{e:?}"), 503),
        }
    }

    /// Records `call`'s pushed commits and sends the streams their events.
    async fn record_pushes(&self, inst: &Rc<Instance>, call: PushedCall) -> Result<Response> {
        let Ok(id) = clax_core::ArtifactId::parse(&call.artifact) else {
            return Response::error("not an artifact ID", 400);
        };
        let pusher = clax_store::pushes::Pusher {
            person: call.person,
            session_id: call.session,
        };
        let out = match clax_http::pushes::reconcile(&inst.app, id, pusher).await {
            Ok(recorded) => Response::from_json(&serde_json::json!({ "recorded": recorded })),
            Err(e) => Response::error(format!("{e:?}"), 503),
        };
        inst.settle().await;
        out
    }

    /// A text message on socket `ws`: a stream's `ping` (the runtime
    /// answers it unless it arrives with other text) is answered `pong`;
    /// a live or room socket's goes to what it carries, and a room
    /// socket's named rooms are kept in its attachment. A held room
    /// socket's (rule 10) waits in the object's storage until a check
    /// finds it stays ([`Instance::judge`]). A message on a socket the
    /// object no longer holds (closed) is dropped.
    fn on_text(&self, inst: &Instance, ws: &WebSocket, att: &mut Attachment, t: &str) {
        let mut sockets = inst.sockets.borrow_mut();
        let Some(s) = sockets.get_mut(&att.sock) else {
            return;
        };
        let mut close: Option<(u16, &'static str)> = None;
        match &mut s.carried {
            Carried::Stream(_) => {
                if t == "ping" {
                    let _ = ws.send_with_str("pong");
                }
            }
            Carried::Live(live) => match live.message(t) {
                Some(LiveStep::Send(r)) => {
                    let _ = ws.send_with_str(r);
                }
                Some(LiveStep::Close(c, r)) => close = Some((c, r)),
                None => {}
            },
            Carried::Room(_) | Carried::Held(_) if t.len() > MAX_ROOM_MESSAGE => {
                close = Some((1009, "message too big"));
            }
            Carried::Held(_) => {
                if !inst.stash(&att.sock, t) {
                    close = Some(room::GIVE_UP);
                }
            }
            Carried::Room(room) => match room.offer(t) {
                // Held, or checked again from what was published before
                // it: kept until a check finds the socket stays.
                room::Offer::Held => {
                    if !inst.stash(&att.sock, t) {
                        close = Some(room::GIVE_UP);
                    }
                }
                room::Offer::Close(c, r) => close = Some((c, r)),
                room::Offer::Taken(frames) => {
                    for f in frames {
                        let _ = ws.send_with_str(f);
                    }
                    let joined = room.joined();
                    if joined != att.rooms {
                        att.rooms = joined;
                        let _ = ws.serialize_attachment(&*att);
                    }
                }
            },
        }
        if let Some((c, r)) = close {
            let _ = ws.close(Some(c), Some(r));
            sockets.remove(&att.sock);
            let _ = inst.forget_stash(&att.sock);
        }
    }

    /// Drops what a closed socket carried: a stream detaches and is dropped
    /// after its grace, freeing its seats; a live or room socket leaves its
    /// hub and its seat at once. The alarm is set for what that leaves due.
    async fn forget(&self, ws: &WebSocket) {
        let Ok(inst) = self.instance() else { return };
        if let Ok(Some(att)) = ws.deserialize_attachment::<Attachment>() {
            inst.sockets.borrow_mut().remove(&att.sock);
            if att.held.is_some() {
                let _ = inst.forget_stash(&att.sock);
            }
        }
        self.schedule(&inst).await;
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    /// A clax's object keeps its state key as 64 hex digits and reads back
    /// the same 32 bytes; anything else it keeps is refused, never taken
    /// as some other key.
    #[test]
    fn a_kept_state_key_reads_back_as_it_was_made() {
        let hex = "00ff10".repeat(10) + "abcd";
        let key = state_key_of(&hex).unwrap();
        assert_eq!(key[0], 0x00);
        assert_eq!(key[1], 0xff);
        assert_eq!(key[31], 0xcd);
        let back: String = key.iter().map(|x| format!("{x:02x}")).collect();
        assert_eq!(back, hex);
        for bad in ["", "ab", &"zz".repeat(32), &"a".repeat(63), &"é".repeat(32)] {
            assert!(state_key_of(bad).is_err(), "{bad}");
        }
    }

    /// The planner refresh and the prune are due [`OPTIMIZE_MS`] after
    /// the last once something was written, and the prune at every alarm
    /// while its last pass left more.
    #[test]
    fn the_alarm_prunes_again_at_once_while_the_last_pass_left_more() {
        let last = 1_000.0;
        let soon = last + 1.0;
        let late = last + OPTIMIZE_MS;
        assert_eq!(
            prune_wanted(false, last, false, soon),
            PruneWanted {
                optimize: false,
                prune: false,
                next: None
            }
        );
        assert_eq!(
            prune_wanted(true, last, false, soon),
            PruneWanted {
                optimize: false,
                prune: false,
                next: Some(late)
            }
        );
        assert_eq!(
            prune_wanted(true, last, false, late),
            PruneWanted {
                optimize: true,
                prune: true,
                next: Some(late)
            }
        );
        for wrote in [false, true] {
            assert_eq!(
                prune_wanted(wrote, last, true, soon),
                PruneWanted {
                    optimize: false,
                    prune: true,
                    next: Some(soon)
                },
                "{wrote}"
            );
        }
    }

    /// A backlog over one pass is drained by alarms one after another,
    /// each running one bounded pass, with no write between them.
    #[test]
    fn a_prune_backlog_drains_over_alarms_of_one_pass_each() {
        use clax_store::bot_runs::{PRUNE_RUNS_PER_TX, PRUNE_TXS_PER_PASS};
        let dir = tempfile::tempdir().unwrap();
        let home = clax_core::Home::at(dir.path().join("clax"));
        let clock = Arc::new(clax_core::working::ManualClock::at("2026-10-21T10:00:00Z"));
        let st = clax_store::Store::open_with_clock(&home, clock).unwrap();
        let capacity = PRUNE_RUNS_PER_TX * PRUNE_TXS_PER_PASS;
        let runs = capacity * 2 + 5;
        rusqlite::Connection::open(home.db_path())
            .unwrap()
            .execute_batch(&format!(
                "INSERT INTO bot_runs (id, artifact_id, person, request, thread_ids_json, status,
                        model, key_source, base_version, created_at, updated_at, ended_at)
                 WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i + 1 < {runs})
                 SELECT printf('01JC%022d', i), 'a', 'u', 'thread', '[]', 'finished',
                        'claude-sonnet-5-5', 'instance', 1, '2026-10-01T00:00:00.000Z',
                        '2026-10-01T00:00:00.000Z', '2026-10-01T00:00:00.000Z'
                   FROM n;
                 INSERT INTO bot_calls (run_id, step_n, seq, attempt, op, args_hash, ok,
                        result_json, at)
                 SELECT id, 1, 0, 1, 'threads.read', 'h', 1, '{{}}', '2026-10-01T00:00:00.000Z'
                   FROM bot_runs;"
            ))
            .unwrap();
        // The first alarm is the planner refresh's, after a write.
        let (mut wrote, mut more, mut now) = (true, false, OPTIMIZE_MS);
        let mut alarms = Vec::new();
        for _ in 0..5 {
            let wanted = prune_wanted(wrote, 0.0, more, now);
            if !wanted.prune {
                break;
            }
            wrote = false;
            let (p, passes) = st
                .prune_ended_runs_while(PRUNE_PASSES_PER_ALARM, None)
                .unwrap();
            alarms.push((p.calls, passes));
            more = p.more;
            now = wanted.next.unwrap_or(now) + MIN_ALARM_MS;
        }
        assert_eq!(alarms, [(capacity, 1), (capacity, 1), (5, 1)]);
    }

    /// The alarm's prune deletes site analytics' daily totals past their
    /// keep (13 calendar months), as an instance with no views still must.
    #[test]
    fn the_alarms_prune_deletes_site_analytics_past_their_keep() {
        use clax_core::analytics::{Batch, DaySums, Device, Seen, View, parse_day};
        let dir = tempfile::tempdir().unwrap();
        let clock = Arc::new(clax_core::working::ManualClock::at("2026-11-19T10:00:00Z"));
        let st =
            clax_store::Store::open_with_clock(&clax_core::Home::at(dir.path().join("c")), clock)
                .unwrap();
        let p = clax_core::publish::validate(
            serde_json::from_value(serde_json::json!({
                "contract": "clax@1.0", "title": "Doc",
                "files": {"index.html": {"content": "<p>", "encoding": "utf8"}}
            }))
            .unwrap(),
        )
        .unwrap();
        let (a, _) = st
            .create_artifact(&clax_core::audit::AuditCtx::DAEMON, p, None)
            .unwrap();
        let aid = clax_core::ArtifactId::parse(&a.id).unwrap();
        let mut batch = Batch::default();
        for d in ["2025-10-18", "2025-10-19"] {
            let mut sums = DaySums::default();
            sums.add(
                &View {
                    path: "index.html".into(),
                    referrer: String::new(),
                    country: "XX".into(),
                    device: Device::Desktop,
                    version: 1,
                    framed: false,
                    load_ms: None,
                    lcp_ms: None,
                },
                Seen::default(),
            );
            batch.sums.insert((a.id.to_string(), d.into()), sums);
        }
        st.analytics_record(&batch).unwrap();
        assert!(!prune_pass(&st), "nothing left for the next alarm");
        let r = st
            .analytics_range(
                &aid,
                parse_day("2025-10-18").unwrap(),
                parse_day("2025-10-19").unwrap(),
            )
            .unwrap();
        let views: Vec<u64> = r.days.iter().map(|d| d.views).collect();
        assert_eq!(views, [0, 1], "2025-10-19 is the oldest day kept");
    }

    /// Records the checks started and waited for, and the wait's bound.
    #[derive(Default)]
    struct Checked(std::sync::Mutex<Vec<String>>);

    #[async_trait::async_trait]
    impl clax_bot::WebSource for Checked {
        async fn search(
            &self,
            _q: &clax_bot::web::SearchQuery,
            _cancel: &clax_bot_sandbox::CancelToken,
        ) -> std::result::Result<clax_bot::web::SearchAnswer, clax_bot::web::WebError> {
            unreachable!()
        }

        async fn fetch(
            &self,
            _url: &clax_bot::web::PublicUrl,
            _format: clax_bot::web::Format,
            _limits: &clax_bot::web::FetchLimits,
            _hop: &(
                 dyn for<'u> Fn(
                &'u clax_bot::web::PublicUrl,
            ) -> std::result::Result<(), clax_bot::web::WebError>
                     + Sync
             ),
            _cancel: &clax_bot_sandbox::CancelToken,
        ) -> std::result::Result<clax_bot::web::FetchedPage, clax_bot::web::WebError> {
            unreachable!()
        }

        fn start_check(&self) {
            self.0.lock().unwrap().push("start".into());
        }

        async fn wait_check(&self, within: std::time::Duration) {
            self.0.lock().unwrap().push(format!("wait {within:?}"));
        }
    }

    #[test]
    fn the_admins_web_view_starts_the_check_and_waits_for_it_bounded() {
        use clax_http::bot::AdminWebCheck;
        let source = Arc::new(Checked::default());
        let view = AdminWebView(worker::send::SendWrapper::new(source.clone()));
        // Nothing happens until the route runs the check.
        let check = view.before_view();
        assert!(source.0.lock().unwrap().is_empty());
        futures_util::FutureExt::now_or_never(check).expect("answers");
        assert_eq!(
            *source.0.lock().unwrap(),
            ["start".to_string(), format!("wait {ADMIN_WEB_WAIT:?}")]
        );
    }

    #[test]
    fn the_deployed_commit_var_names_the_commit_over_the_build() {
        assert_eq!(build_commit(""), BUILD_COMMIT);
        assert_eq!(build_commit("0123abc"), "0123abc");
    }

    #[test]
    fn a_set_owner_token_must_be_long_enough_to_be_unguessable() {
        assert!(checked_token("hunter2").is_err());
        assert!(checked_token(&"a".repeat(MIN_TOKEN_CHARS - 1)).is_err());
        let e = checked_token("short").unwrap_err();
        assert!(e.contains("CLAX_TOKEN") && e.contains("32"), "{e}");
        assert!(checked_token(&"a".repeat(MIN_TOKEN_CHARS)).is_ok());
    }

    #[test]
    fn the_site_domain_follows_the_hosted_rule() {
        let public = "https://clax.example.com";
        let run = sites_of(true, "Clax.Run", public).unwrap().unwrap();
        assert_eq!(run.domain(), "clax.run");
        assert_eq!(sites_of(true, "", public), Ok(None));
        assert_eq!(sites_of(false, "clax.run", public), Ok(None));
        let local = sites_of(true, "localhost", "http://localhost:8787").unwrap();
        assert_eq!(local.unwrap().domain(), "localhost");
        for shared in ["clax.example.com", "example.com", "sites.clax.example.com"] {
            let e = sites_of(true, shared, public).unwrap_err();
            assert!(
                e.contains("SITE_DOMAIN") && e.contains("PUBLIC_ORIGIN"),
                "{shared}: {e}"
            );
        }
        for bad in ["https://clax.run", "clax.run:443", ".clax.run", "10.0.0.1"] {
            let e = sites_of(true, bad, public).unwrap_err();
            assert!(e.contains("bare domain name"), "{bad}: {e}");
        }
    }

    #[test]
    fn request_bodies_share_one_budget_and_give_it_back_when_dropped() {
        let budget = BodyBudget::default();
        let mut a = budget.hold();
        assert!(a.grow_to(MAX_BODY));
        let mut b = budget.hold();
        assert!(b.grow_to(MAX_BODY));
        // A third body of any size waits for one of them.
        let mut c = budget.hold();
        assert!(!c.grow_to(1));
        assert_eq!(budget.held.get(), BODY_BUDGET);
        // Holding what it holds already, or less, takes nothing more.
        assert!(a.grow_to(MAX_BODY / 2));
        drop(a);
        assert!(c.grow_to(MAX_BODY));
        drop((b, c));
        assert_eq!(budget.held.get(), 0);
    }

    #[test]
    fn a_body_without_a_credential_is_small() {
        assert_eq!(body_limit(false, false), MAX_ANONYMOUS_BODY);
        assert_eq!(body_limit(true, false), MAX_BODY);
        assert_eq!(body_limit(false, true), MAX_BODY);
        // Within the isolate's 128 MB, beside what the body is made into.
        const { assert!(BODY_BUDGET <= 32 << 20 && MAX_BODY * 2 <= BODY_BUDGET) };
    }

    #[test]
    fn a_stream_attachment_written_before_kinds_reads_as_a_stream() {
        let old = r#"{"sock":"ab","stream":"cd","viewer":"01J00000000000000000000000"}"#;
        let a: Attachment = serde_json::from_str(old).unwrap();
        assert_eq!((a.kind, a.stream.as_str()), (Kind::Stream, "cd"));
        let again = serde_json::to_string(&a).unwrap();
        assert!(!again.contains("kind"), "{again}");
        let room = Attachment {
            kind: Kind::Room,
            sock: "ab".into(),
            stream: String::new(),
            aid: "7q3k9mzx2b4t".into(),
            peer: "0123456789abcdef".into(),
            rooms: vec!["chat".into()],
            site: None,
            held: None,
            pass: None,
            announce: false,
            creds: SocketCredentials {
                session: Some("f".repeat(64)),
                ..SocketCredentials::default()
            },
        };
        let json = serde_json::to_string(&room).unwrap();
        assert!(json.len() < 2048, "{json}");
        assert!(!json.contains("site"), "{json}");
        let back: Attachment = serde_json::from_str(&json).unwrap();
        assert_eq!(
            (back.kind, back.rooms, back.site),
            (Kind::Room, vec!["chat".to_string()], None)
        );
    }

    #[test]
    fn a_ticketed_stream_keeps_its_pass_across_a_wake_within_the_platforms_bound() {
        let att = Attachment {
            kind: Kind::Stream,
            sock: "a".repeat(32),
            stream: "01HZY0000000000000000000000".into(),
            aid: String::new(),
            peer: String::new(),
            rooms: Vec::new(),
            site: None,
            held: None,
            // The longest pass (`clax_core::access::MAX_ENCODED_LEN`'s docs).
            pass: Some("p".repeat(394)),
            announce: true,
            creds: SocketCredentials {
                session: Some("c".repeat(64)),
                address: Some("2001:db8::1".into()),
                ..SocketCredentials::default()
            },
        };
        let json = serde_json::to_string(&att).unwrap();
        assert!(json.len() < 2048, "{} bytes: {json}", json.len());
        let back: Attachment = serde_json::from_str(&json).unwrap();
        assert_eq!(back.pass, att.pass);
        assert!(back.announce);
    }

    #[test]
    fn a_stream_that_named_no_claxs_own_stream_reopens_naming_none() {
        // An attachment written before `announce` existed, or of a clax's
        // own stream, reads as one that names none.
        let back: Attachment =
            serde_json::from_str(r#"{"sock":"a","stream":"s","session":"c"}"#).unwrap();
        assert!(!back.announce);
        assert!(!serde_json::to_string(&back).unwrap().contains("announce"));
    }

    #[test]
    fn a_site_room_socket_keeps_its_site_credentials_across_a_wake() {
        let base = || Attachment {
            kind: Kind::Room,
            sock: "a".repeat(32),
            stream: String::new(),
            aid: "7q3k9mzx2b4t".into(),
            peer: "0123456789abcdef".into(),
            rooms: (0..8).map(|i| format!("room-{i:0>40}")).collect(),
            site: None,
            held: None,
            pass: None,
            announce: false,
            creds: SocketCredentials {
                viewer: Some("01J00000000000000000000000".into()),
                token: Some("0".repeat(16)),
                address: Some("2001:db8::1".into()),
                ..SocketCredentials::default()
            },
        };
        for site in [
            SiteCredentials::Pass("e".repeat(64)),
            SiteCredentials::Visitor(format!("v_{}", "0".repeat(22))),
        ] {
            let att = Attachment {
                site: Some(site.clone()),
                ..base()
            };
            let json = serde_json::to_string(&att).unwrap();
            assert!(json.len() < 2048, "{} bytes: {json}", json.len());
            let back: Attachment = serde_json::from_str(&json).unwrap();
            assert_eq!(back.site, Some(site));
            // The site's credentials sit beside the socket's own, which
            // keep their names.
            assert_eq!(back.creds, base().creds);
        }
    }
}
