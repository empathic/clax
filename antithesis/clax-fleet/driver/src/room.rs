//! A room socket (`GET /api/artifacts/{aid}/room`, docs/contract.md "Rooms")
//! as one browser tab holds it, and what that tab would show: the peers of
//! one named room with their presence, and the messages relayed to it, in
//! the order they arrived.

use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::io::ErrorKind;
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};
use tungstenite::{Message, WebSocket};

/// One read waits this long for a frame.
const POLL: Duration = Duration::from_millis(50);

pub struct Sock {
    ws: WebSocket<TcpStream>,
    pub label: String,
    /// The pod it was opened through.
    pub pod: usize,
    /// The named room this tab watches.
    pub room: String,
    /// The room's peers as this tab holds them: label -> presence.
    pub peers: BTreeMap<String, Value>,
    /// Whether a `peers` snapshot of the room has arrived.
    pub listed: bool,
    /// Snapshots of the room after the first: the socket fell behind, and
    /// frames in between are lost by design.
    pub resyncs: u32,
    /// The room's messages, as `(sender, token)`, in arrival order.
    pub msgs: Vec<(String, String)>,
    /// Emit and join IDs answered `ack`: whether the emit was dropped.
    pub acks: HashMap<u64, bool>,
    pub nacks: Vec<String>,
    /// Peers reported `left`.
    pub left: Vec<String>,
    /// Why the socket ended, once it has.
    pub closed: Option<String>,
    /// What the protocol does not allow, as seen by this tab.
    pub wrong: Vec<String>,
    welcomed: bool,
}

impl Sock {
    /// Opens the socket through `addr` (a pod, as `http://host:port`) and
    /// reads its `welcome`.
    pub fn open(addr: &str, pod: usize, host: &str, origin: &str, cookie: &str, path: &str, label: &str, room: &str) -> Result<Sock, String> {
        let hostport = addr.trim_start_matches("http://");
        let sa = hostport.to_socket_addrs().map_err(|e| e.to_string())?.next().ok_or("no address")?;
        let tcp = TcpStream::connect_timeout(&sa, Duration::from_secs(2)).map_err(|e| e.to_string())?;
        tcp.set_nodelay(true).ok();
        tcp.set_read_timeout(Some(Duration::from_secs(4))).map_err(|e| e.to_string())?;
        tcp.set_write_timeout(Some(Duration::from_secs(3))).map_err(|e| e.to_string())?;
        use tungstenite::client::IntoClientRequest;
        let mut req = format!("ws://{host}{path}").into_client_request().map_err(|e| e.to_string())?;
        for (k, v) in [("Origin", origin), ("Cookie", cookie)] {
            req.headers_mut().insert(k, v.parse().map_err(|_| format!("{k} is not a header value"))?);
        }
        let (ws, _) = tungstenite::client::client(req, tcp).map_err(|e| match e {
            tungstenite::HandshakeError::Failure(tungstenite::Error::Http(r)) => format!(
                "{} {}",
                r.status().as_u16(),
                r.body().as_ref().map(|b| String::from_utf8_lossy(b).chars().take(200).collect::<String>()).unwrap_or_default()
            ),
            e => e.to_string(),
        })?;
        ws.get_ref().set_read_timeout(Some(POLL)).map_err(|e| e.to_string())?;
        let mut s = Sock {
            ws,
            label: label.into(),
            pod,
            room: room.into(),
            peers: BTreeMap::new(),
            listed: false,
            resyncs: 0,
            msgs: Vec::new(),
            acks: HashMap::new(),
            nacks: Vec::new(),
            left: Vec::new(),
            closed: None,
            wrong: Vec::new(),
            welcomed: false,
        };
        s.pump(Instant::now() + Duration::from_secs(4), |s| s.welcomed);
        if s.welcomed { Ok(s) } else { Err(s.closed.clone().unwrap_or_else(|| "no welcome".into())) }
    }

    pub fn send(&mut self, frame: Value) -> bool {
        if self.closed.is_some() {
            return false;
        }
        match self.ws.send(Message::Text(frame.to_string().into())) {
            Ok(()) => true,
            Err(e) => {
                self.closed = Some(format!("write: {e}"));
                false
            }
        }
    }

    /// Reads frames until `done` holds, the socket ends or `until` passes.
    pub fn pump(&mut self, until: Instant, done: impl Fn(&Sock) -> bool) -> bool {
        loop {
            if done(self) {
                return true;
            }
            if self.closed.is_some() || Instant::now() >= until {
                return false;
            }
            match self.ws.read() {
                Ok(Message::Text(t)) => {
                    let t: &str = t.as_ref();
                    match serde_json::from_str::<Value>(t) {
                        Ok(v) => self.take(&v),
                        Err(_) => self.wrong.push(format!("not JSON: {}", t.chars().take(120).collect::<String>())),
                    }
                }
                Ok(Message::Close(f)) => {
                    self.closed = Some(match f {
                        Some(f) => format!("{} {}", u16::from(f.code), f.reason),
                        None => "close".into(),
                    });
                }
                Ok(_) => {}
                Err(tungstenite::Error::Io(e)) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                Err(e) => self.closed = Some(format!("read: {e}")),
            }
        }
    }

    fn take(&mut self, v: &Value) {
        let mine = v["room"].as_str() == Some(self.room.as_str());
        match v["t"].as_str().unwrap_or("") {
            "welcome" => {
                self.welcomed = true;
                if v["peer"].as_str() != Some(self.label.as_str()) {
                    self.wrong.push(format!("welcomed as {}", v["peer"]));
                }
            }
            "peers" if mine => {
                if self.listed {
                    self.resyncs += 1;
                }
                self.listed = true;
                self.peers.clear();
                for p in v["peers"].as_array().into_iter().flatten() {
                    self.upsert(p);
                }
                if !self.peers.contains_key(&self.label) {
                    self.wrong.push("a snapshot of the room without the peer it is sent to".into());
                }
            }
            "peer" if mine => self.upsert(&v["peer"]),
            "left" if mine => {
                let p = v["peer"].as_str().unwrap_or("").to_string();
                self.peers.remove(&p);
                self.left.push(p);
            }
            "msg" if mine => {
                let m = &v["msg"];
                let from = m["peer"].as_str().unwrap_or("").to_string();
                // Every tab here is the owner's: `isMe` on all, `sameTab`
                // on its own.
                if m["isMe"].as_bool() != Some(true) || m["sameTab"].as_bool() != Some(from == self.label) {
                    self.wrong.push(format!("isMe {} and sameTab {} on a message from {from}", m["isMe"], m["sameTab"]));
                }
                self.msgs.push((from, m["data"]["token"].as_str().unwrap_or("").to_string()));
            }
            "ack" => {
                if let Some(id) = v["id"].as_u64() {
                    self.acks.insert(id, v["dropped"].as_bool().unwrap_or(false));
                }
            }
            "nack" => self.nacks.push(format!("{} {}", v["code"], v["message"])),
            "peers" | "peer" | "left" | "msg" if v["room"].is_null() => {}
            t => self.wrong.push(format!("a frame for another room, or of no known kind: {t} {}", v["room"])),
        }
    }

    fn upsert(&mut self, p: &Value) {
        let label = p["peer"].as_str().unwrap_or("").to_string();
        if p["isMe"].as_bool() != Some(true) || p["sameTab"].as_bool() != Some(label == self.label) {
            self.wrong.push(format!("isMe {} and sameTab {} on peer {label}", p["isMe"], p["sameTab"]));
        }
        self.peers.insert(label, p["presence"].clone());
    }

    pub fn close(mut self) {
        let _ = self.ws.close(None);
        let _ = self.ws.flush();
    }

    pub fn shown(&self) -> Value {
        json!({ "label": self.label, "pod": self.pod, "closed": self.closed, "resyncs": self.resyncs,
                "peers": self.peers, "messages": self.msgs.len(), "nacks": self.nacks, "wrong": self.wrong })
    }
}
