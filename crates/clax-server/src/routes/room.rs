//! `GET /api/artifacts/<aid>/room?peer=<label>`: the `room` capability's
//! WebSocket (spec §6, §9; contract `room.d.ts`). The shell opens one per open
//! document of the artifact in both frame modes and reuses the document's
//! peer label when it reconnects; a page never reaches it (a foreign `Origin`
//! is refused before the upgrade). The caller's level is fixed when the
//! socket opens ([`Subscriber::resolve`]: the `?token=` query parameter, never
//! logged, with or without the viewer cookie; see `docs/contract.md` "Room
//! protocol") and decides which topics it may send on: a topic declared `"interact"` in `capabilities.room.topics` admits
//! `interact` and above, every other topic `admin` and above; presence admits
//! everyone. Frames are the JSON objects of `docs/contract.md` "Room protocol".
//! A person beyond the artifact's live seats is a spectator (spec
//! 2026-10-11-clax-dev-hosted-design §7, §16.1): while they are, each emit
//! is nacked `spectator` and their presence is dropped; the seat is asked
//! at each one ([`clax_http::seats::is_spectator`]), so a viewer who joins live
//! sends again on the same socket.
//!
//! Rooms are keyed by artifact, not by version ([`clax_realtime::room`]): a socket
//! stays open across new versions that keep declaring `room`.
//!
//! A socket opened on an artifact's site host (`/_clax/api/room`) keeps its
//! caller's [`SiteCredentials`] (its pass, or a visitor's ID) on the
//! socket and is checked again by them, by the artifact's app object
//! (rule 10 of the access design of 2026-12-17): a holder's whenever its
//! app object keeps new facts (`Event::SiteAccess`) or who may read
//! changes (`Event::Access`),
//! before the next message it sends after such a change, and when a host
//! reopens it ([`reopen`]); a visitor's when the site is closed to the
//! world.
//!
//! Close codes: 4403 `not_granted` (the artifact is missing or does not declare
//! `room`), 4403 `revoked` (the artifact was deleted while the socket was
//! open, a new version stopped declaring `room`, or its site caller no
//! longer reads it), 4401 `reproof` (its site pass was proved too long ago
//! to be renewed without a ticket, or passed the hard limit: the page
//! connects again, with the pass its browser holds now), 4409 `replaced`
//! (a newer socket took this peer label), 1001 when the daemon shuts down.
//!
//! A site socket is registered with its server's app objects while it is
//! open (`clax_http::app_access::AppSites::hold_socket`), so their alarm
//! checks it again when its session expires or its pass passes the hard
//! limit, with no other event. The registration holds the pass the socket
//! lives by, which every check reads ([`follow`]): the renewal of its pass
//! once answered (rules 11 and 12), and a newer pass of the same session its
//! browser presents on the site's `POST /_clax/api/room/pass` (rule 12,
//! [`room_pass`]), so a page whose pass the shell made again in the
//! background goes on past the hour and the hard limit of the pass it
//! connected with.

#[cfg(not(target_arch = "wasm32"))]
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::response::{IntoResponse, Response};
use clax_core::db::{Caller, Level};
use clax_core::room::{
    MAX_JOINED, Topics, check_json, check_presence, peer_label_ok, room_name_ok, topic_ok,
};
use clax_core::{CoreError, Event};
use clax_http::db_caller::Subscriber;
use clax_http::error::ApiError;
use clax_http::headers::parse_id;
use clax_http::site_access::{SiteCaller, SiteCredentials};
use clax_http::state::AppState;
use clax_http::viewer::SameOrigin;
use clax_realtime::room::{Frame, Membership, Rooms, Sender, Who};
use clax_rt::time::Instant;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;
#[cfg(not(target_arch = "wasm32"))]
use std::time::Duration;
#[cfg(not(target_arch = "wasm32"))]
use tokio_stream::StreamExt;
#[cfg(not(target_arch = "wasm32"))]
use tokio_stream::StreamMap;
#[cfg(not(target_arch = "wasm32"))]
use tokio_stream::wrappers::BroadcastStream;
#[cfg(not(target_arch = "wasm32"))]
use tokio_stream::wrappers::errors::BroadcastStreamRecvError;

/// Most bytes the daemon reads of one WebSocket message (and frame). A frame
/// carries at most [`clax_core::room::MAX_JSON_BYTES`] of `data` or presence
/// plus its envelope; a larger message closes the socket (1009) before it is
/// held in memory whole.
pub const MAX_ROOM_MESSAGE_BYTES: usize = 64 * 1024;

/// Sends per second that emits and presence share, and the burst (`room.d.ts` `emit`).
pub const SEND_RATE: f64 = 40.0;
pub const SEND_BURST: f64 = 80.0;

/// A token bucket of [`SEND_RATE`] per second holding at most [`SEND_BURST`].
pub struct Budget {
    tokens: f64,
    at: Instant,
}

impl Budget {
    pub fn new(now: Instant) -> Budget {
        Budget {
            tokens: SEND_BURST,
            at: now,
        }
    }

    /// Takes one send if the budget allows it at `now`.
    pub fn take(&mut self, now: Instant) -> bool {
        let elapsed = now.saturating_duration_since(self.at).as_secs_f64();
        self.tokens = (self.tokens + elapsed * SEND_RATE).min(SEND_BURST);
        self.at = now;
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

/// The route's own query field; `token` is read by [`Subscriber`].
#[derive(Deserialize)]
pub struct RoomQuery {
    peer: String,
}

#[derive(Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
enum ClientMsg {
    Presence {
        room: Option<String>,
        state: Value,
    },
    Emit {
        id: u64,
        room: Option<String>,
        topic: String,
        #[serde(default)]
        data: Option<Value>,
    },
    Join {
        id: u64,
        room: String,
    },
    Leave {
        room: String,
    },
}

#[cfg(not(target_arch = "wasm32"))]
type Streams = StreamMap<Option<String>, BroadcastStream<Arc<Frame>>>;

/// Where a socket's rooms' frames arrive: a task's [`Streams`], or the
/// receivers a host drains itself ([`RoomSocket`]).
trait Subs {
    fn add(&mut self, room: Option<String>, rx: tokio::sync::broadcast::Receiver<Arc<Frame>>);
    fn remove(&mut self, room: &Option<String>);
}

#[cfg(not(target_arch = "wasm32"))]
impl Subs for Streams {
    fn add(&mut self, room: Option<String>, rx: tokio::sync::broadcast::Receiver<Arc<Frame>>) {
        self.insert(room, BroadcastStream::new(rx));
    }
    fn remove(&mut self, room: &Option<String>) {
        StreamMap::remove(self, room);
    }
}

type Receivers = BTreeMap<Option<String>, tokio::sync::broadcast::Receiver<Arc<Frame>>>;

impl Subs for Receivers {
    fn add(&mut self, room: Option<String>, rx: tokio::sync::broadcast::Receiver<Arc<Frame>>) {
        self.insert(room, rx);
    }
    fn remove(&mut self, room: &Option<String>) {
        BTreeMap::remove(self, room);
    }
}

/// `GET /api/artifacts/{aid}/room`.
#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::too_many_arguments)]
pub async fn room(
    State(s): State<AppState>,
    d: clax_http::agent::DeniedToGrants,
    Path(aid): Path<String>,
    Query(q): Query<RoomQuery>,
    _o: SameOrigin,
    subscriber: Subscriber,
    headers: axum::http::HeaderMap,
    extensions: axum::http::Extensions,
    ws: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    // The room streams presence and documents to people (spec §7.5).
    d.refuse_agents()?;
    let id = parse_id(&aid)?;
    if !peer_label_ok(&q.peer) {
        return Err(ApiError::bad_request(
            "invalid_argument",
            "peer is 16 characters of [0-9a-z]",
        ));
    }
    let slot = s
        .sockets
        .admit(&clax_http::socket_caps::SocketClient::of_request(
            &s,
            &headers,
            &extensions,
        ))?;
    let aid = id.as_str().to_string();
    // The seat its emits and presence are checked against (a spectator's
    // are refused, spec 2026-10-11-clax-dev-hosted-design §7, §16.1).
    let seat = match d.caller(&s).await {
        Ok(c) => clax_http::seats::write_claim(&s, &c, &id).await?,
        Err(_) => None,
    };
    let kept = subscriber.credentials(&s.token, &extensions).session;
    let hosted = s.hosted.is_some();
    let (artifact, caller) = s
        .store_call(move |st| {
            let caller = subscriber.resolve_at(st, hosted, id.as_str())?;
            Ok((st.get_artifact(&id)?, caller))
        })
        .await?;
    let declared = artifact
        .as_ref()
        .filter(|a| a.capabilities.get("room").is_some());
    let topics = declared.map(|a| Topics::from_capabilities(&a.capabilities).unwrap_or_default());
    let declares_user = declared.is_some_and(|a| a.capabilities.get("user").is_some());
    let Caller { level, viewer, .. } = caller;
    let site = extensions
        .get::<SiteCaller>()
        .and_then(|c| SiteCredentials::of(c, &extensions));
    // A public-host socket of a hosted browser session is checked again
    // by that session.
    let hosted_session = site.is_none().then_some(kept).flatten();
    let who = Who {
        peer: q.peer,
        by: if declares_user { viewer.clone() } else { None },
        viewer,
    };
    let ended = crate::routes::events::owner_session_ended(&s, &extensions);
    Ok(ws
        .max_message_size(MAX_ROOM_MESSAGE_BYTES)
        .max_frame_size(MAX_ROOM_MESSAGE_BYTES)
        .on_upgrade(move |socket| {
            session(
                s,
                aid,
                who,
                level,
                topics,
                seat,
                site,
                hosted_session,
                slot,
                ended,
                socket,
            )
        }))
}

#[cfg(not(target_arch = "wasm32"))]
fn close(code: u16, reason: &'static str) -> Message {
    Message::Close(Some(CloseFrame {
        code,
        reason: reason.into(),
    }))
}

fn wire_peer(who: &Who, presence: &Map<String, Value>, me: &Who) -> Value {
    let mut v = serde_json::to_value(Sender::render(who, me)).expect("sender serialises");
    v["presence"] = Value::Object(presence.clone());
    v
}

fn peers_frame(room: &Option<String>, m: &Membership, me: &Who) -> Value {
    let peers: Vec<Value> = m
        .snapshot()
        .iter()
        .map(|(w, p)| wire_peer(w, p, me))
        .collect();
    json!({"t": "peers", "room": room, "peers": peers})
}

fn render(room: &Option<String>, f: &Frame, me: &Who) -> Value {
    match f {
        Frame::Peer { who, presence } => {
            json!({"t": "peer", "room": room, "peer": wire_peer(who, presence, me)})
        }
        Frame::Left { peer } => json!({"t": "left", "room": room, "peer": peer}),
        Frame::Msg { who, topic, data } => {
            let mut msg = serde_json::to_value(Sender::render(who, me)).expect("sender serialises");
            msg["topic"] = json!(topic);
            if let Some(d) = data {
                msg["data"] = d.clone();
            }
            json!({"t": "msg", "room": room, "msg": msg})
        }
    }
}

fn message_of(e: CoreError) -> String {
    match e {
        CoreError::Invalid { message, .. } => message,
        other => other.to_string(),
    }
}

/// One socket's rooms and send budget.
struct Conn {
    rooms: Arc<Rooms>,
    aid: String,
    who: Who,
    level: Level,
    topics: Topics,
    lobby: Membership,
    named: BTreeMap<String, Membership>,
    budget: Budget,
    /// Presence that arrived past the budget, latest per room.
    pending: BTreeMap<Option<String>, Map<String, Value>>,
    seats: Arc<clax_http::seats::LiveSeats>,
    /// The seat this socket's writes are checked against
    /// ([`clax_http::seats::write_claim`]).
    claim: Option<clax_core::seats::Claim>,
}

impl Conn {
    fn member(&self, room: &Option<String>) -> Option<&Membership> {
        match room {
            None => Some(&self.lobby),
            Some(n) => self.named.get(n),
        }
    }

    /// Whether the socket's viewer is a spectator now: their emits are
    /// refused and their presence is dropped.
    fn spectator(&self) -> bool {
        clax_http::seats::is_spectator(&self.seats, &self.aid, self.claim.as_ref())
    }

    fn handle(&mut self, text: &str, streams: &mut impl Subs) -> Vec<Value> {
        let Ok(msg) = serde_json::from_str::<ClientMsg>(text) else {
            tracing::debug!("room: ignored a malformed frame");
            return Vec::new();
        };
        match msg {
            ClientMsg::Presence { room, state } => {
                if check_presence(&state).is_err()
                    || self.member(&room).is_none()
                    || self.spectator()
                {
                    return Vec::new();
                }
                let Value::Object(map) = state else {
                    return Vec::new();
                };
                if self.budget.take(Instant::now()) {
                    self.pending.remove(&room);
                    self.member(&room).expect("checked above").set_presence(map);
                } else {
                    self.pending.insert(room, map);
                }
                Vec::new()
            }
            ClientMsg::Emit {
                id,
                room,
                topic,
                data,
            } => {
                let nack = |code: &str, message: String| json!({"t": "nack", "id": id, "code": code, "message": message});
                if !topic_ok(&topic) {
                    return vec![nack(
                        "invalid_argument",
                        format!("'{topic}' is not a topic (^[a-z][a-z0-9_.-]{{0,47}}$)"),
                    )];
                }
                if let Some(d) = &data
                    && let Err(e) = check_json("data", d)
                {
                    return vec![nack("invalid_argument", message_of(e))];
                }
                if self.level < self.topics.send_level(&topic) {
                    return vec![nack(
                        "not_permitted",
                        format!("this viewer may not send on '{topic}'"),
                    )];
                }
                if self.member(&room).is_none() {
                    return vec![nack(
                        "invalid_argument",
                        "this page is not in that room".into(),
                    )];
                }
                if self.spectator() {
                    return vec![nack(
                        clax_core::seats::SPECTATOR_CODE,
                        clax_core::seats::SPECTATOR_MESSAGE.into(),
                    )];
                }
                if !self.budget.take(Instant::now()) {
                    return vec![json!({"t": "ack", "id": id, "dropped": true})];
                }
                self.member(&room).expect("checked above").emit(topic, data);
                vec![json!({"t": "ack", "id": id})]
            }
            ClientMsg::Join { id, room } => {
                if !room_name_ok(&room) {
                    return vec![json!({"t": "nack", "id": id, "code": "invalid_argument",
                        "message": format!("'{room}' is not a room name (^[a-z0-9][a-z0-9_.-]{{0,47}}$)")})];
                }
                if self.named.contains_key(&room) {
                    return vec![json!({"t": "ack", "id": id})];
                }
                if self.named.len() >= MAX_JOINED {
                    return vec![json!({"t": "nack", "id": id, "code": "limit_reached",
                        "message": format!("a page may be in at most {MAX_JOINED} named rooms")})];
                }
                let (m, rx) = self.rooms.enter(&self.aid, Some(&room), self.who.clone());
                let key = Some(room.clone());
                let snapshot = peers_frame(&key, &m, &self.who);
                streams.add(key, rx);
                self.named.insert(room, m);
                vec![snapshot, json!({"t": "ack", "id": id})]
            }
            ClientMsg::Leave { room } => {
                self.pending.remove(&Some(room.clone()));
                Subs::remove(streams, &Some(room.clone()));
                self.named.remove(&room);
                Vec::new()
            }
        }
    }

    /// Sends presence that waited for the budget, while the budget allows.
    fn flush(&mut self) {
        while let Some(room) = self.pending.keys().next().cloned() {
            if !self.budget.take(Instant::now()) {
                return;
            }
            let map = self.pending.remove(&room).expect("key just read");
            if let Some(m) = self.member(&room) {
                m.set_presence(map);
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::too_many_arguments)]
async fn session(
    s: AppState,
    aid: String,
    who: Who,
    level: Level,
    topics: Option<Topics>,
    seat: Option<clax_core::seats::Claim>,
    site: Option<SiteCredentials>,
    session: Option<String>,
    _slot: clax_http::socket_caps::SocketSlot,
    mut ended: std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>,
    mut socket: WebSocket,
) {
    use tokio::sync::broadcast::error::RecvError;
    let Some(topics) = topics else {
        let _ = socket.send(close(4403, "not_granted")).await;
        return;
    };
    // A label another viewer holds is theirs (4403 `peer_taken`).
    let Some(claim) = s.rooms.claim(&aid, &who.peer, who.viewer.as_deref()) else {
        let _ = socket.send(close(4403, "peer_taken")).await;
        return;
    };
    let (lobby, rx) = s.rooms.enter(&aid, None, who.clone());
    let mut streams: Streams = StreamMap::new();
    streams.insert(None, BroadcastStream::new(rx));
    let mut conn = Conn {
        rooms: s.rooms.clone(),
        aid: aid.clone(),
        who: who.clone(),
        level,
        topics,
        lobby,
        named: BTreeMap::new(),
        budget: Budget::new(Instant::now()),
        pending: BTreeMap::new(),
        seats: s.seats.clone(),
        claim: seat,
    };
    let mut events = s.events.subscribe();
    let mut check = RoomCheck {
        aid: aid.clone(),
        site,
        session,
    };
    let hold = site_hold(&s, &check);
    let mut shutdown = s.shutdown.clone();
    let mut tick = tokio::time::interval(Duration::from_millis(25));
    // Rule 10: while its pass's renewal is unanswered the socket is held:
    // it takes no frame from its page (its reads pause, what the page sends
    // waits in the connection) and sends none (what its rooms carry waits
    // in their streams), and is checked again every `ASK_AGAIN_S` and at
    // each event until it stays or closes; held past `GIVE_UP_S` it closes
    // to connect again. `held`: since when, by the server's clock;
    // `stashed`: a message read as the check that held it ran.
    let mut held: Option<i64> = None;
    let mut stashed: Option<Option<Result<Message, axum::Error>>> = None;
    let mut held_tick = tokio::time::interval(Duration::from_secs(
        clax_core::access::app::ASK_AGAIN_S.unsigned_abs(),
    ));
    let hello = [
        json!({"t": "welcome", "peer": who.peer}),
        peers_frame(&None, &conn.lobby, &who),
    ];
    for v in hello {
        if socket
            .send(Message::Text(v.to_string().into()))
            .await
            .is_err()
        {
            return;
        }
    }
    loop {
        // In the order written: what was published (a change to who may
        // read, a peer label taken, the session ended) is acted on before
        // a frame or message ready with it goes through.
        let out: Vec<Value> = tokio::select! {
            biased;
            () = claim.replaced.notified() => {
                drop(conn);
                let _ = socket.send(close(4409, "replaced")).await;
                return;
            }
            // The owner browser session it was opened with ended.
            () = &mut ended => {
                drop(conn);
                let _ = socket.send(close(4403, "revoked")).await;
                return;
            }
            ev = events.recv() => {
                follow(&mut check, hold.as_ref());
                let found = match ev {
                    Ok(stamped) => check.ended_by(&s, &stamped.event).await,
                    // Whatever was missed may have ended it.
                    Err(RecvError::Lagged(_)) => Some(check.standing(&s).await),
                    Err(RecvError::Closed) => return,
                };
                if let Some((code, why)) = held_after(s.apps.now(), found, &mut held) {
                    drop(conn);
                    let _ = socket.send(close(code, why)).await;
                    return;
                }
                match stashed.take_if(|_| held.is_none()) {
                    Some(msg) => match took(&mut conn, msg, &mut streams) {
                        Some(out) => out,
                        None => return,
                    },
                    None => continue,
                }
            }
            _ = held_tick.tick(), if held.is_some() => {
                follow(&mut check, hold.as_ref());
                let found = Some(check.standing(&s).await);
                if let Some((code, why)) = held_after(s.apps.now(), found, &mut held) {
                    drop(conn);
                    let _ = socket.send(close(code, why)).await;
                    return;
                }
                match stashed.take_if(|_| held.is_none()) {
                    Some(msg) => match took(&mut conn, msg, &mut streams) {
                        Some(out) => out,
                        None => return,
                    },
                    None => continue,
                }
            }
            Ok(()) = shutdown.changed() => {
                if *shutdown.borrow() {
                    let _ = socket.send(close(1001, "shutting down")).await;
                    return;
                }
                continue;
            }
            Some((room, item)) = streams.next(), if held.is_none() => {
                // Nothing goes out past its pass's hard limit or its
                // session's expiry, however late its alarm rings.
                follow(&mut check, hold.as_ref());
                if let Some((code, why)) = check.lapsed(&s) {
                    drop(conn);
                    let _ = socket.send(close(code, why)).await;
                    return;
                }
                match item {
                    Ok(frame) => vec![render(&room, &frame, &who)],
                    Err(BroadcastStreamRecvError::Lagged(_)) => {
                        conn.member(&room).map(|m| vec![peers_frame(&room, m, &who)]).unwrap_or_default()
                    }
                }
            }
            msg = socket.recv(), if held.is_none() => {
                // The events published before this message are acted on
                // first: a right lost is lost for the very next message,
                // and a socket held waits with it.
                follow(&mut check, hold.as_ref());
                let found = check.ended_by_pending(&s, &mut events).await;
                if let Some((code, why)) = held_after(s.apps.now(), found, &mut held) {
                    drop(conn);
                    let _ = socket.send(close(code, why)).await;
                    return;
                }
                // Nor is anything taken past them.
                if let Some((code, why)) = check.lapsed(&s) {
                    drop(conn);
                    let _ = socket.send(close(code, why)).await;
                    return;
                }
                if held.is_some() {
                    stashed = Some(msg);
                    continue;
                }
                match took(&mut conn, msg, &mut streams) {
                    Some(out) => out,
                    None => return,
                }
            }
            _ = tick.tick(), if held.is_none() => {
                conn.flush();
                continue;
            }
        };
        for v in out {
            if socket
                .send(Message::Text(v.to_string().into()))
                .await
                .is_err()
            {
                return;
            }
        }
    }
}

/// What a page's message `msg` makes its socket send: `None` when it ends
/// the socket.
#[cfg(not(target_arch = "wasm32"))]
fn took(
    conn: &mut Conn,
    msg: Option<Result<Message, axum::Error>>,
    streams: &mut Streams,
) -> Option<Vec<Value>> {
    match msg {
        Some(Ok(Message::Text(t))) => Some(conn.handle(t.as_str(), streams)),
        Some(Ok(Message::Close(_)) | Err(_)) | None => None,
        Some(Ok(_)) => Some(Vec::new()),
    }
}

/// What check `found` (none: nothing asked) does, at `now` (the server's
/// clock, Unix seconds), to a socket held since `held`: it stays (no
/// longer held), it is held (from now, if it was not), or it closes, and
/// held past `GIVE_UP_S` it closes [`GIVE_UP`], to connect again. The
/// daemon's room loop and a host that holds the socket itself
/// ([`RoomSocket::judge`]) both hold by it.
pub fn held_after(
    now: i64,
    found: Option<Standing>,
    held: &mut Option<i64>,
) -> Option<(u16, &'static str)> {
    match found? {
        Standing::Stays => {
            *held = None;
            None
        }
        Standing::Close(code, why) => Some((code, why)),
        Standing::Held => {
            let since = *held.get_or_insert(now);
            (now.saturating_sub(since) >= clax_core::access::app::GIVE_UP_S).then_some(GIVE_UP)
        }
    }
}

/// The close of a socket held past `GIVE_UP_S`: 1013 `try again`.
pub const GIVE_UP: (u16, &str) = (1013, "try again");

/// What a check finds of a room socket ([`RoomCheck::standing`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// It may stay.
    Stays,
    /// Its site pass's renewal is unanswered (rule 10): it neither sends
    /// nor takes until a check finds it stays or closes.
    Held,
    /// It closes with this code and reason.
    Close(u16, &'static str),
}

/// What a room socket is checked again by ([`RoomStep::Recheck`]): its
/// artifact; on a site host the credentials its caller was let in by; on
/// the public host the hosted browser session (its hash) it was opened
/// with, if any.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomCheck {
    pub aid: String,
    pub site: Option<SiteCredentials>,
    pub session: Option<String>,
}

impl RoomCheck {
    /// Whether the socket may stay: its artifact still declares `room`
    /// ([`still_declared`]); on a site host, its credentials still let
    /// its caller in ([`SiteCredentials::check`]); opened with a hosted
    /// session, that session is still live and still reads the artifact
    /// ([`clax_http::hosted::session_reads`]).
    pub async fn stays(&self, s: &AppState) -> bool {
        self.closing(s).await.is_none()
    }

    /// How the socket closes when it may no longer stay
    /// ([`RoomCheck::stays`]): 4401 `reproof` when its site pass is only
    /// too old to renew without a ticket
    /// ([`clax_http::app_access::AppSites::reproof`]), else 4403 `revoked`.
    pub async fn closing(&self, s: &AppState) -> Option<(u16, &'static str)> {
        match self.standing(s).await {
            Standing::Close(code, why) => Some((code, why)),
            Standing::Stays | Standing::Held => None,
        }
    }

    /// How a site socket closes before it carries another message, by the
    /// time alone (rule 10): 4401 `reproof` once its pass passed the hard
    /// limit, 4403 `revoked` once its session expired, whether or not its
    /// alarm has rung yet ([`clax_http::app_access::AppSites::socket_lapsed`]).
    pub fn lapsed(&self, s: &AppState) -> Option<(u16, &'static str)> {
        use clax_core::access::{NotServed, app::Refusal};
        let site = self.site.as_ref()?;
        let id = parse_id(&self.aid).ok()?;
        match s.apps.socket_lapsed(&id, &site.attachment()) {
            Ok(Some(Refusal::NotServed(NotServed::ProvedTooLongAgo))) => Some((4401, "reproof")),
            Ok(Some(_)) => Some(REVOKED),
            Ok(None) | Err(_) => None,
        }
    }

    /// What a check finds of the socket: it stays, it is held for its site
    /// pass's renewal (rule 10), or it closes ([`RoomCheck::closing`]).
    pub async fn standing(&self, s: &AppState) -> Standing {
        if !still_declared(s, &self.aid).await {
            return Standing::Close(REVOKED.0, REVOKED.1);
        }
        match self.site_stays(s).await {
            SiteStay::Stays => {}
            SiteStay::Held => return Standing::Held,
            SiteStay::Reproof => return Standing::Close(4401, "reproof"),
            SiteStay::Refused => return Standing::Close(REVOKED.0, REVOKED.1),
        }
        if !self.session_stays(s).await {
            return Standing::Close(REVOKED.0, REVOKED.1);
        }
        Standing::Stays
    }

    /// Whether the hosted session the socket was opened with still reads
    /// its artifact (a socket opened with none always does).
    async fn session_stays(&self, s: &AppState) -> bool {
        let Some(hash) = self.session.clone() else {
            return true;
        };
        // A clax's own server holds no hosted session: the instance, which
        // decided the socket's caller ([`RoomDecision`]), answers.
        if let Some(link) = &s.instance_link {
            return link.session_reads(&hash, &self.aid).await;
        }
        let aid = self.aid.clone();
        matches!(
            s.store_call(move |st| match st.browser_session_of_hash(&hash)? {
                Some(sv) => clax_http::hosted::session_reads(st, &sv, &aid),
                None => Ok(false),
            })
            .await,
            Ok(true)
        )
    }

    /// Whether the socket's site credentials still let its caller in (a
    /// socket opened on the public host has none and always does).
    async fn site_stays(&self, s: &AppState) -> SiteStay {
        let Some(site) = self.site.clone() else {
            return SiteStay::Stays;
        };
        let Ok(id) = parse_id(&self.aid) else {
            return SiteStay::Refused;
        };
        match site.verdict(s, &id).await {
            Ok(Ok(_)) => SiteStay::Stays,
            Err(CoreError::WouldBlock { .. }) => SiteStay::Held,
            Ok(Err(why))
                if s.apps
                    .reproof(&id, &site.attachment(), &why)
                    .unwrap_or(false) =>
            {
                SiteStay::Reproof
            }
            _ => SiteStay::Refused,
        }
    }

    /// What event `e` asks of the socket: [`Ask::Close`] when the artifact
    /// was deleted, or its site closed to the world and the socket is a
    /// visitor's; [`Ask::Recheck`] after a new version (it may drop `room`;
    /// a metadata edit emits no event and takes effect at the next
    /// connection), and, for a holder's socket on a site host, after its
    /// site's access or who may read the artifact changed; for a socket
    /// opened with a hosted session, after who may read it changed.
    fn ask(&self, e: &Event) -> Ask {
        let holder = self.site.as_ref().is_some_and(|c| !c.visitor());
        let reader = holder || self.session.is_some();
        match e {
            Event::ArtifactDeleted { artifact_id } if *artifact_id == self.aid => Ask::Close,
            Event::Version { artifact_id, .. } if *artifact_id == self.aid => Ask::Recheck,
            Event::SiteAccess { artifact_id, world } if *artifact_id == self.aid => {
                match &self.site {
                    Some(c) if c.visitor() && !world => Ask::Close,
                    Some(_) if holder => Ask::Recheck,
                    // The app object's new facts may be who reads: a
                    // hosted session's socket asks the instance again.
                    None if self.session.is_some() => Ask::Recheck,
                    _ => Ask::Nothing,
                }
            }
            Event::Access { artifact_id, .. }
                if reader && artifact_id.as_deref().is_none_or(|a| a == self.aid) =>
            {
                Ask::Recheck
            }
            _ => Ask::Nothing,
        }
    }

    /// What event `e` finds of the socket ([`RoomCheck::ask`], a recheck
    /// answered by [`RoomCheck::standing`]); `None` when it asks nothing.
    #[cfg(not(target_arch = "wasm32"))]
    async fn ended_by(&self, s: &AppState, e: &Event) -> Option<Standing> {
        match self.ask(e) {
            Ask::Close => Some(Standing::Close(REVOKED.0, REVOKED.1)),
            Ask::Recheck => Some(self.standing(s).await),
            Ask::Nothing => None,
        }
    }

    /// What the events already waiting in `events` find of the socket, if
    /// one asks anything; each one read is consumed.
    #[cfg(not(target_arch = "wasm32"))]
    async fn ended_by_pending(
        &self,
        s: &AppState,
        events: &mut tokio::sync::broadcast::Receiver<clax_core::events::Stamped>,
    ) -> Option<Standing> {
        use tokio::sync::broadcast::error::TryRecvError;
        let mut recheck = false;
        loop {
            match events.try_recv() {
                Ok(stamped) => match self.ask(&stamped.event) {
                    Ask::Close => return Some(Standing::Close(REVOKED.0, REVOKED.1)),
                    Ask::Recheck => recheck = true,
                    Ask::Nothing => {}
                },
                Err(TryRecvError::Lagged(_)) => recheck = true,
                Err(_) => break,
            }
        }
        if recheck {
            Some(self.standing(s).await)
        } else {
            None
        }
    }
}

/// The close of a socket whose caller no longer reads its artifact.
const REVOKED: (u16, &str) = (4403, "revoked");

/// What a site socket's credentials say on a check ([`RoomCheck::closing`]).
enum SiteStay {
    Stays,
    /// Its pass's renewal is unanswered (rule 10).
    Held,
    /// Refused only for a pass too old to renew without a ticket.
    Reproof,
    Refused,
}

/// `POST /_clax/api/room/pass` on an artifact's site host (rule 12 of the
/// access design of 2026-12-17): the pass the request was served on (its
/// site cookie's, or the renewal of it its access check answered with) is
/// presented to the artifact's open room sockets, and each that lives by
/// an older pass of the same session (or a link pass, for a link pass's)
/// lives by it from now on
/// ([`clax_http::app_access::AppSites::newer_pass`]). A pass never travels
/// in a message: the browser presents the one its cookie holds. Answers
/// `{"sockets": n}`, how many took it; a visitor's request, which carries
/// no pass, none.
///
/// # Errors
/// The app object's storage's.
pub async fn room_pass(
    s: &AppState,
    aid: &clax_core::ArtifactId,
    pass: Option<&str>,
) -> Result<Response, ApiError> {
    let sockets = match pass {
        Some(p) => s.apps.newer_pass(aid, p)?,
        None => 0,
    };
    Ok(axum::Json(json!({ "sockets": sockets })).into_response())
}

/// `check`'s site credentials follow the pass its registration `hold`
/// lives by now ([`clax_http::app_access::SocketHold::pass`]: the renewal
/// of it answered, or a newer pass its browser presented, rule 12): whether
/// they changed.
fn follow(check: &mut RoomCheck, hold: Option<&clax_http::app_access::SocketHold>) -> bool {
    let (Some(SiteCredentials::Pass(held)), Some(now)) =
        (check.site.as_mut(), hold.and_then(|h| h.pass()))
    else {
        return false;
    };
    if *held == now {
        return false;
    }
    *held = now;
    true
}

impl RoomCheck {
    /// Its site credentials follow the pass `hold` lives by now
    /// ([`clax_http::app_access::SocketHold::pass`]): whether they changed.
    pub fn follow(&mut self, hold: Option<&clax_http::app_access::SocketHold>) -> bool {
        follow(self, hold)
    }

    /// The registration of a site socket checked by this with `s`'s app
    /// objects, for a host that holds the socket itself (see the module
    /// docs); none for a socket on the public host.
    pub fn hold(&self, s: &AppState) -> Option<clax_http::app_access::SocketHold> {
        site_hold(s, self)
    }
}

/// A site socket's registration with its server's app objects, for their
/// alarm (see the module docs); none for a socket on the public host.
fn site_hold(s: &AppState, check: &RoomCheck) -> Option<clax_http::app_access::SocketHold> {
    let site = check.site.as_ref()?;
    let id = parse_id(&check.aid).ok()?;
    Some(s.apps.hold_socket(&id, site.attachment()))
}

/// What an event asks of a room socket ([`RoomCheck::ask`]).
#[derive(Debug, PartialEq, Eq)]
enum Ask {
    Nothing,
    Close,
    Recheck,
}

/// What a host that holds a room socket itself does with a message its page
/// sent ([`RoomSocket::offer`]).
#[derive(Debug, PartialEq, Eq)]
pub enum Offer {
    /// Taken: send these frames.
    Taken(Vec<String>),
    /// Not taken yet: keep it, in order, until a check finds the socket
    /// stays.
    Held,
    /// Close the socket with this code and reason.
    Close(u16, &'static str),
}

/// What a host that holds a room socket itself (a Durable Object) does next.
#[derive(Debug, PartialEq, Eq)]
pub enum RoomStep {
    /// Send this text frame.
    Send(String),
    /// Close the socket with this code and reason; the [`RoomSocket`] is
    /// done.
    Close(u16, &'static str),
    /// A new version of the artifact, or (for a site holder's socket) a
    /// change to who may read it: close `revoked` unless the socket still
    /// [`RoomCheck::stays`].
    Recheck(RoomCheck),
}

/// A room socket driven by its host, step by step, where [`session`]'s
/// task cannot run: the host sends what [`RoomSocket::open`] gives first,
/// hands it every text message ([`RoomSocket::message`]), and after each
/// request, message and alarm sends what [`RoomSocket::drain`] gives. The
/// rules are [`session`]'s; presence held back by the send budget goes out
/// at the next drain, not on a 25 ms tick. Dropping it leaves its rooms.
///
/// The host answers each [`RoomStep::Recheck`] with
/// [`RoomSocket::judge`]: a socket held for its pass's renewal (rule 10)
/// sends nothing from its rooms (they wait in its receivers) until a check
/// finds it stays, and the host keeps what its page sends meanwhile and
/// hands it over ([`RoomSocket::message`]) only once it does.
pub struct RoomSocket {
    conn: Conn,
    /// Held for its pass's renewal since then (the server's clock).
    held: Option<i64>,
    /// A site socket's check asked and not yet judged
    /// ([`RoomSocket::judge`]): it is held meanwhile, from the moment the
    /// change that asks it is heard (rule 10).
    checking: bool,
    /// A check asked by an event [`RoomSocket::offer`] heard, for the next
    /// drain to give its host.
    recheck_due: bool,
    receivers: Receivers,
    claim: clax_realtime::room::Claim,
    events: tokio::sync::broadcast::Receiver<clax_core::events::Stamped>,
    /// What it is checked again by.
    check: RoomCheck,
    /// Its place in its client's cap ([`clax_http::socket_caps`]).
    _slot: Option<clax_http::socket_caps::SocketSlot>,
    /// Its server, whose app objects judge each message it carries
    /// ([`RoomCheck::lapsed`]).
    server: AppState,
    /// On a site host, its place among its site's sockets, which the app
    /// object's alarm checks again (see the module docs), and which holds
    /// the pass it lives by now ([`follow`]).
    hold: Option<clax_http::app_access::SocketHold>,
}

/// What a room socket is opened with: the artifact, the peer label, the
/// viewer and level, the topics its artifact declares (`None`: it declares
/// no `room`), and the seat its writes are checked against.
pub struct RoomAdmission {
    pub aid: String,
    pub who: Who,
    pub level: Level,
    pub topics: Option<Topics>,
    pub seat: Option<clax_core::seats::Claim>,
    /// What its site host's access let its caller in by, for a socket
    /// opened there.
    pub site: Option<SiteCredentials>,
    /// The hosted browser session (its hash) a public-host socket was
    /// opened with ([`RoomCheck::session`]).
    pub session: Option<String>,
}

impl RoomSocket {
    /// Enters the lobby and each of `rooms` (named rooms the socket was in
    /// before its host lost them): the socket and its first frames (the
    /// welcome and the lobby's peers, then each named room's peers); for
    /// an artifact that declares no `room`, the close to send.
    ///
    /// # Errors
    /// As above.
    pub fn open(
        s: &AppState,
        a: RoomAdmission,
        rooms: &[String],
    ) -> Result<(RoomSocket, Vec<String>), RoomStep> {
        let Some(topics) = a.topics else {
            return Err(RoomStep::Close(4403, "not_granted"));
        };
        let Some(claim) = s.rooms.claim(&a.aid, &a.who.peer, a.who.viewer.as_deref()) else {
            return Err(RoomStep::Close(4403, "peer_taken"));
        };
        let (lobby, rx) = s.rooms.enter(&a.aid, None, a.who.clone());
        let mut receivers = Receivers::new();
        receivers.insert(None, rx);
        let check = RoomCheck {
            aid: a.aid.clone(),
            site: a.site,
            session: a.session,
        };
        let mut conn = Conn {
            rooms: s.rooms.clone(),
            aid: a.aid,
            who: a.who.clone(),
            level: a.level,
            topics,
            lobby,
            named: BTreeMap::new(),
            budget: Budget::new(Instant::now()),
            pending: BTreeMap::new(),
            seats: s.seats.clone(),
            claim: a.seat,
        };
        let mut first = vec![
            json!({"t": "welcome", "peer": a.who.peer}).to_string(),
            peers_frame(&None, &conn.lobby, &a.who).to_string(),
        ];
        for r in rooms.iter().filter(|r| room_name_ok(r)).take(MAX_JOINED) {
            let (m, rx) = s.rooms.enter(&conn.aid, Some(r), a.who.clone());
            let key = Some(r.clone());
            first.push(peers_frame(&key, &m, &a.who).to_string());
            receivers.insert(key, rx);
            conn.named.insert(r.clone(), m);
        }
        Ok((
            RoomSocket {
                conn,
                held: None,
                checking: false,
                recheck_due: false,
                receivers,
                claim,
                events: s.events.subscribe(),
                hold: site_hold(s, &check),
                check,
                _slot: None,
                server: s.clone(),
            },
            first,
        ))
    }

    /// This socket, holding `slot` (its client's place under the cap) until
    /// it drops.
    pub fn holding(mut self, slot: clax_http::socket_caps::SocketSlot) -> RoomSocket {
        self._slot = Some(slot);
        self
    }

    /// The artifact the socket is on.
    pub fn artifact(&self) -> &str {
        &self.conn.aid
    }

    /// What its site host's access let its caller in by, for a socket
    /// opened there: what its host keeps to reopen it ([`reopen`]). The
    /// pass in it is the one it lives by as of its last
    /// [`RoomSocket::follow_pass`].
    pub fn site(&self) -> Option<&SiteCredentials> {
        self.check.site.as_ref()
    }

    /// Follows the pass the socket lives by now (the renewal of its pass
    /// answered, or a newer pass its browser presented on its site, rule
    /// 12): its site credentials when they changed, for its host to keep in
    /// their place.
    pub fn follow_pass(&mut self) -> Option<SiteCredentials> {
        follow(&mut self.check, self.hold.as_ref()).then(|| self.check.site.clone())?
    }

    /// Since when (the server's clock) the socket is held for its pass's
    /// renewal (rule 10), if it is.
    pub fn held_since(&self) -> Option<i64> {
        self.held
    }

    /// What the socket is checked again by: for its host to check a held
    /// socket again at its alarm. It carries the pass the socket lives by
    /// now.
    pub fn check(&self) -> RoomCheck {
        let mut check = self.check.clone();
        follow(&mut check, self.hold.as_ref());
        check
    }

    /// What check `found`, at `now` (the server's clock), does to the
    /// socket ([`held_after`]): the close to send, or `None` while it
    /// stays or is held.
    pub fn judge(&mut self, now: i64, found: Standing) -> Option<(u16, &'static str)> {
        self.checking = false;
        held_after(now, Some(found), &mut self.held)
    }

    /// Whether the socket neither takes what its page sends nor sends what
    /// its rooms carry: held for its pass's renewal, or a site socket
    /// whose check is asked and not judged yet (rule 10).
    pub fn holds(&self) -> bool {
        self.held.is_some() || self.checking
    }

    /// What the events published since the last look ask of the socket:
    /// its close, or whether it is to be checked again.
    fn heard(&mut self) -> Result<bool, RoomStep> {
        let mut recheck = false;
        loop {
            match self.events.try_recv() {
                Ok(stamped) => match self.check.ask(&stamped.event) {
                    Ask::Close => return Err(RoomStep::Close(REVOKED.0, REVOKED.1)),
                    Ask::Recheck => recheck = true,
                    Ask::Nothing => {}
                },
                Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => recheck = true,
                Err(_) => return Ok(recheck),
            }
        }
    }

    /// How it closes before it carries another message, by the time alone
    /// ([`RoomCheck::lapsed`]).
    fn lapses(&mut self) -> Option<(u16, &'static str)> {
        follow(&mut self.check, self.hold.as_ref());
        self.check.lapsed(&self.server)
    }

    /// A check asked: a site socket is held until it is judged.
    fn asked(&mut self) {
        if self.check.site.is_some() {
            self.checking = true;
        }
    }

    /// The page's text message `t`, as it arrives: what was published
    /// before it is acted on first, as the daemon's room loop does. Its
    /// answering frames ([`Offer::Taken`]); [`Offer::Held`] while the
    /// socket [`RoomSocket::holds`], a check asked by what was published
    /// included, for its host to keep and hand over once the socket stays
    /// ([`RoomSocket::message`]); or the close to send.
    pub fn offer(&mut self, t: &str) -> Offer {
        match self.heard() {
            Err(RoomStep::Close(code, why)) => return Offer::Close(code, why),
            Ok(true) => {
                self.recheck_due = true;
                self.asked();
            }
            _ => {}
        }
        if self.holds() {
            return Offer::Held;
        }
        if let Some((code, why)) = self.lapses() {
            return Offer::Close(code, why);
        }
        Offer::Taken(self.message(t))
    }

    /// The named rooms the socket is in, for its host to keep.
    pub fn joined(&self) -> Vec<String> {
        self.conn.named.keys().cloned().collect()
    }

    /// The socket's text message `t`: the frames that answer it.
    pub fn message(&mut self, t: &str) -> Vec<String> {
        self.conn
            .handle(t, &mut self.receivers)
            .into_iter()
            .map(|v| v.to_string())
            .collect()
    }

    /// The frames its rooms sent since the last drain, then the close when
    /// a newer socket took its peer label, the artifact was deleted or (a
    /// visitor's) its site closed to the world, or [`RoomStep::Recheck`]
    /// after a new version and (a site holder's) after a change to who may
    /// read the artifact ([`RoomCheck::ask`]); the host answers it with
    /// [`RoomCheck::standing`] and [`RoomSocket::judge`]. A held socket
    /// takes none of its rooms' frames and sends no presence: they wait; so
    /// does a site socket from the drain that asks its check until the
    /// check is judged.
    pub fn drain(&mut self) -> Vec<RoomStep> {
        use futures::FutureExt;
        let mut out = Vec::new();
        if self.claim.replaced.notified().now_or_never().is_some() {
            out.push(RoomStep::Close(4409, "replaced"));
            return out;
        }
        let recheck = match self.heard() {
            Err(close) => {
                out.push(close);
                return out;
            }
            Ok(heard) => heard || std::mem::take(&mut self.recheck_due),
        };
        if recheck {
            self.asked();
        }
        if self.holds() {
            if recheck {
                out.push(RoomStep::Recheck(self.check()));
            }
            return out;
        }
        // Nothing goes out past its pass's hard limit or its session's
        // expiry, however late its alarm rings.
        if let Some((code, why)) = self.lapses() {
            out.push(RoomStep::Close(code, why));
            return out;
        }
        self.conn.flush();
        let who = self.conn.who.clone();
        for (room, rx) in &mut self.receivers {
            loop {
                match rx.try_recv() {
                    Ok(frame) => out.push(RoomStep::Send(render(room, &frame, &who).to_string())),
                    Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => {
                        let snap = match room {
                            None => Some(&self.conn.lobby),
                            Some(n) => self.conn.named.get(n),
                        };
                        if let Some(m) = snap {
                            out.push(RoomStep::Send(peers_frame(room, m, &who).to_string()));
                        }
                    }
                    Err(_) => break,
                }
            }
        }
        if recheck {
            out.push(RoomStep::Recheck(self.check()));
        }
        out
    }
}

/// Whether artifact `aid` still declares `room` (part of
/// [`RoomCheck::stays`]).
pub async fn still_declared(s: &AppState, aid: &str) -> bool {
    let Ok(id) = parse_id(aid) else {
        return false;
    };
    matches!(
        s.store_call(move |st| st.get_artifact(&id)).await,
        Ok(Some(a)) if a.capabilities.get("room").is_some()
    )
}

/// How the room route admits a socket of `aid` for `peer`, from the store:
/// the artifact's topics, the viewer and level `level_of` gives, and the
/// seat `caller`'s writes are checked against.
fn admission(
    st: &clax_store::Store,
    aid: &str,
    peer: String,
    caller: Option<&clax_http::auth::Caller>,
    resolved: Caller,
    site: Option<SiteCredentials>,
    session: Option<String>,
) -> clax_core::Result<RoomAdmission> {
    let id = clax_core::ArtifactId::parse(aid).map_err(|_| CoreError::NotFound)?;
    let artifact = st.get_artifact(&id)?;
    let declared = artifact
        .as_ref()
        .filter(|a| a.capabilities.get("room").is_some());
    let topics = declared.map(|a| Topics::from_capabilities(&a.capabilities).unwrap_or_default());
    let declares_user = declared.is_some_and(|a| a.capabilities.get("user").is_some());
    let seat = match caller {
        Some(
            c @ (clax_http::auth::Caller::Person { .. } | clax_http::auth::Caller::Viewer { .. }),
        ) => clax_http::seats::claim_for(st, c, aid)?,
        _ => None,
    };
    let Caller { level, viewer, .. } = resolved;
    Ok(RoomAdmission {
        aid: aid.to_string(),
        who: Who {
            peer,
            by: if declares_user { viewer.clone() } else { None },
            viewer,
        },
        level,
        topics,
        seat,
        site,
        session,
    })
}

/// What [`RoomOpened`] carries: the socket and its first frames (or the
/// close to send at once), its peer label and the credentials to reopen
/// it with.
pub type RoomOpen = (
    Result<(RoomSocket, Vec<String>), RoomStep>,
    String,
    clax_http::identity::SocketCredentials,
);

/// A room socket a host opened for its own WebSocket: the response of `GET
/// /api/artifacts/<aid>/room` on wasm32 carries it as an extension.
#[derive(Clone)]
pub struct RoomOpened(pub std::sync::Arc<std::sync::Mutex<Option<RoomOpen>>>);

/// Marks a `GET /api/artifacts/<aid>/room` on wasm32 that another server
/// holds the socket of (a clax's own, whose store cannot decide an app
/// host's caller): the route admits it as ever, refusing it as ever, and
/// answers `200` with the [`RoomDecision`] instead of opening a socket.
#[derive(Clone, Copy, Debug)]
pub struct RoomDecideOnly;

/// Who a room socket's caller is, as the server that admitted it decided
/// ([`RoomDecideOnly`], [`readmit`]), for the server that holds the socket
/// ([`RoomSocket::open_decided`]): the peer and who it speaks for, the
/// level, the seat its writes are checked against, the hosted browser
/// session (its hash) it is checked again by, and the credentials it is
/// decided again by after its host lost it.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RoomDecision {
    pub peer: String,
    pub by: Option<String>,
    pub viewer: Option<String>,
    pub level: Level,
    pub seat: Option<clax_core::seats::Claim>,
    pub session: Option<String>,
    pub creds: clax_http::identity::SocketCredentials,
}

impl RoomDecision {
    /// The decision of `a`, admitted with `creds`.
    pub fn of(a: RoomAdmission, creds: clax_http::identity::SocketCredentials) -> RoomDecision {
        RoomDecision {
            peer: a.who.peer,
            by: a.who.by,
            viewer: a.who.viewer,
            level: a.level,
            seat: a.seat,
            session: a.session,
            creds,
        }
    }
}

impl RoomSocket {
    /// A socket of `aid` for the caller `d` another server decided, in
    /// `rooms`, on this server's own rooms: the topics are what this
    /// server's store says `aid` declares (`None`, and so `not_granted`,
    /// when it holds no such artifact).
    ///
    /// # Errors
    /// As [`RoomSocket::open`].
    pub async fn open_decided(
        s: &AppState,
        aid: &str,
        d: RoomDecision,
        rooms: &[String],
    ) -> Result<(RoomSocket, Vec<String>), RoomStep> {
        let id = clax_core::ArtifactId::parse(aid).ok();
        let artifact = match id {
            Some(id) => s
                .store_call(move |st| st.get_artifact(&id))
                .await
                .ok()
                .flatten(),
            None => None,
        };
        let topics = artifact
            .as_ref()
            .filter(|a| a.capabilities.get("room").is_some())
            .map(|a| Topics::from_capabilities(&a.capabilities).unwrap_or_default());
        let a = RoomAdmission {
            aid: aid.to_string(),
            who: Who {
                peer: d.peer,
                by: d.by,
                viewer: d.viewer,
            },
            level: d.level,
            topics,
            seat: d.seat,
            site: None,
            session: d.session,
        };
        RoomSocket::open(s, a, rooms)
    }
}

/// `GET /api/artifacts/{aid}/room` on wasm32, where the socket is the
/// host's (a Durable Object's): admitted as [`room`] admits it, and
/// answered `200` with a [`RoomOpened`] extension the host replaces with
/// its socket; any other request is 426 `websocket_required`.
#[cfg(target_arch = "wasm32")]
#[allow(clippy::too_many_arguments)]
pub async fn room_socket(
    State(s): State<AppState>,
    d: clax_http::agent::DeniedToGrants,
    Path(aid): Path<String>,
    Query(q): Query<RoomQuery>,
    _o: SameOrigin,
    subscriber: Subscriber,
    extensions: axum::http::Extensions,
    headers: axum::http::HeaderMap,
) -> Result<Response, ApiError> {
    d.refuse_agents()?;
    let upgrade = headers
        .get(axum::http::header::UPGRADE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("websocket"));
    if !upgrade {
        return Err(ApiError::new(
            axum::http::StatusCode::UPGRADE_REQUIRED,
            "websocket_required",
            "the room rides a WebSocket",
        ));
    }
    let id = parse_id(&aid)?;
    if !peer_label_ok(&q.peer) {
        return Err(ApiError::bad_request(
            "invalid_argument",
            "peer is 16 characters of [0-9a-z]",
        ));
    }
    let aid = id.as_str().to_string();
    let client = clax_http::socket_caps::SocketClient::of_request(&s, &headers, &extensions);
    // Decided for another server's socket: that server counts it.
    let decide = extensions.get::<RoomDecideOnly>().is_some();
    let slot = if decide {
        None
    } else {
        Some(s.sockets.admit(&client)?)
    };
    let caller = d.caller(&s).await.ok();
    let mut creds = subscriber.credentials(&s.token, &extensions);
    creds.address = client.address();
    let (a, peer) = (aid.clone(), q.peer.clone());
    let site = extensions
        .get::<SiteCaller>()
        .and_then(|c| SiteCredentials::of(c, &extensions));
    let session = site.is_none().then(|| creds.session.clone()).flatten();
    let hosted = s.hosted.is_some();
    let admitted = s
        .store_call(move |st| {
            let resolved = subscriber.resolve_at(st, hosted, &a)?;
            admission(st, &a, peer, caller.as_ref(), resolved, site, session)
        })
        .await?;
    if decide {
        return Ok(axum::Json(RoomDecision::of(admitted, creds)).into_response());
    }
    let opened = RoomSocket::open(&s, admitted, &[]).map(|(r, f)| match slot {
        Some(slot) => (r.holding(slot), f),
        None => (r, f),
    });
    let mut res = axum::http::StatusCode::OK.into_response();
    res.extensions_mut()
        .insert(RoomOpened(std::sync::Arc::new(std::sync::Mutex::new(
            Some((opened, q.peer, creds)),
        ))));
    Ok(res)
}

/// Reopens a room socket of `aid` under `peer`, in `rooms`, kept with
/// `creds` (and `site`, for one opened on the artifact's site host) by a
/// host that lost its server (a Durable Object woken from hibernation):
/// admitted again as [`room`] admits it, as whoever the credentials are
/// now, a hosted session still reading the page. On a site host its caller
/// is found again from `site` by the artifact's app object
/// ([`SiteCredentials::check`]: a pass it still serves, a visitor's site
/// still open to the world) and its identity rebuilt as the site API
/// builds it. `None` when it may no longer open: the host closes it. On a
/// hosted daemon that is also a socket opened on the public host with
/// neither the token nor a session, or whose session has ended. A site
/// socket whose pass's renewal its check is waiting for is not opened but
/// held (rule 10): [`RoomStep::Recheck`] with what it is checked by, for
/// its host to hold and check again at its alarm.
pub async fn reopen(
    s: &AppState,
    aid: &str,
    peer: &str,
    rooms: &[String],
    creds: &clax_http::identity::SocketCredentials,
    site: Option<&SiteCredentials>,
) -> Option<Result<(RoomSocket, Vec<String>), RoomStep>> {
    let client = clax_http::socket_caps::SocketClient::of_credentials(creds);
    let admitted = match admit_again(s, aid, peer, creds, site).await {
        Ok(a) => a,
        Err(Readmit::Held) => {
            return Some(Err(RoomStep::Recheck(RoomCheck {
                aid: aid.to_string(),
                site: site.cloned(),
                session: None,
            })));
        }
        Err(Readmit::Gone) => return None,
    };
    let slot = s.sockets.hold(&client);
    Some(RoomSocket::open(s, admitted, rooms).map(|(r, f)| (r.holding(slot), f)))
}

/// How [`reopen`] admits a room socket of `aid` under `peer` again, kept
/// with `creds` (and `site`, for one opened on the artifact's site host):
/// what it is opened with, or `None` when it may no longer open. A host
/// that holds the socket for another server's decision asks that server
/// this ([`RoomDecision::of`]).
pub async fn readmit(
    s: &AppState,
    aid: &str,
    peer: &str,
    creds: &clax_http::identity::SocketCredentials,
    site: Option<&SiteCredentials>,
) -> Option<RoomAdmission> {
    admit_again(s, aid, peer, creds, site).await.ok()
}

/// Why [`admit_again`] admits no socket.
enum Readmit {
    /// Its site pass's renewal is not answered yet (rule 10).
    Held,
    /// It may no longer open.
    Gone,
}

/// [`readmit`], telling a site socket held for its pass's renewal from one
/// that may no longer open.
async fn admit_again(
    s: &AppState,
    aid: &str,
    peer: &str,
    creds: &clax_http::identity::SocketCredentials,
    site: Option<&SiteCredentials>,
) -> Result<RoomAdmission, Readmit> {
    let (creds, a, token, peer, site) = (
        creds.clone(),
        aid.to_string(),
        s.token.clone(),
        peer.to_string(),
        site.cloned(),
    );
    let hosted = s.hosted.is_some();
    // A site socket's caller is its app object's to find again (rule 10).
    let found = match &site {
        Some(sc) => {
            let id = clax_core::ArtifactId::parse(&a).map_err(|_| Readmit::Gone)?;
            match sc.check(s, &id).await {
                Ok(Some(found)) => Some(found),
                Err(CoreError::WouldBlock { .. }) => return Err(Readmit::Held),
                Ok(None) | Err(_) => return Err(Readmit::Gone),
            }
        }
        None => None,
    };
    s.store_call(move |st| {
        let (who, session) = creds.reopen(st, &token)?;
        if let (Some(sc), Some(found)) = (site, found) {
            let who = super::site_api::site_hosted_request(st, hosted, &found)?.identity(who);
            let caller = who.caller(st, None).ok();
            if caller
                .as_ref()
                .is_some_and(clax_http::auth::Caller::is_agent)
            {
                return Err(CoreError::NotFound);
            }
            let resolved = clax_http::db_caller::site_caller_at(st, hosted, &found, &a)?;
            return admission(st, &a, peer, caller.as_ref(), resolved, Some(sc), None);
        }
        // On a hosted daemon only a session or the token opened it.
        if hosted && session.is_none() && !who.token {
            return Err(CoreError::NotFound);
        }
        if let Some(sv) = &session
            && !clax_http::hosted::session_reads(st, sv, &a)?
        {
            return Err(CoreError::NotFound);
        }
        // The token on a hosted daemon is the owner's, scoped as the
        // owner's session is.
        if hosted
            && session.is_none()
            && !clax_http::hosted::MemberRights::owner(st)?.allows_at(
                st,
                (clax_core::rights::RightType::Artifacts, "read"),
                &a,
            )?
        {
            return Err(CoreError::NotFound);
        }
        let caller = who.caller(st, None).ok();
        if caller
            .as_ref()
            .is_some_and(clax_http::auth::Caller::is_agent)
        {
            return Err(CoreError::NotFound);
        }
        let resolved = clax_http::db_caller::base_caller_at(st, hosted, who.token, &who, &a)?;
        admission(
            st,
            &a,
            peer,
            caller.as_ref(),
            resolved,
            None,
            creds.session.clone(),
        )
    })
    .await
    .map_err(|_| Readmit::Gone)
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    /// A socket is held from the first check that holds it, stays held
    /// through later ones until `GIVE_UP_S` from then, closes 1013 past it,
    /// and is free again at the first check that finds it stays.
    #[test]
    fn a_held_socket_stays_held_until_it_stays_or_gives_up() {
        use clax_core::access::app::GIVE_UP_S;
        let mut held = None;
        assert_eq!(held_after(100, None, &mut held), None);
        assert_eq!(held, None, "nothing asked holds nothing");
        assert_eq!(held_after(100, Some(Standing::Held), &mut held), None);
        assert_eq!(held, Some(100));
        assert_eq!(
            held_after(100 + GIVE_UP_S - 1, Some(Standing::Held), &mut held),
            None
        );
        assert_eq!(held, Some(100), "held since its first check");
        assert_eq!(held_after(130, Some(Standing::Stays), &mut held), None);
        assert_eq!(held, None);
        assert_eq!(held_after(200, Some(Standing::Held), &mut held), None);
        assert_eq!(
            held_after(200 + GIVE_UP_S, Some(Standing::Held), &mut held),
            Some(GIVE_UP)
        );
        assert_eq!(
            held_after(201, Some(Standing::Close(4403, "revoked")), &mut held),
            Some((4403, "revoked"))
        );
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "t0 is an origin only: the budget is given each time, t0 plus a fixed offset"
    )]
    #[test]
    fn the_budget_allows_a_burst_of_80_then_40_a_second() {
        let t0 = Instant::now();
        let mut b = Budget::new(t0);
        assert!((0..80).all(|_| b.take(t0)));
        assert!(!b.take(t0));
        assert!(b.take(t0 + Duration::from_millis(25)));
        assert!(!b.take(t0 + Duration::from_millis(25)));
    }
}
