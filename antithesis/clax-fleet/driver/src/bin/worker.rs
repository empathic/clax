//! The Antithesis workload driver for the hosted Worker
//! (antithesis/README.md, "clax-worker"): each clax's site is served by a
//! Durable Object of its own, which holds a copy of what the instance
//! records. The driver writes through the app host, reads through each
//! clax's site host, and checks that the site says what the instance was
//! told: the version it serves, who it admits, and that neither goes back.

#[path = "../room.rs"]
mod room;

use antithesis_instrumentation as _;
use antithesis_sdk::{assert_always, assert_reachable, assert_sometimes};
use hegel::TestCase;
use hegel::generators as gs;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, RwLock};
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(4);
const PUBLISH_TIMEOUT: Duration = Duration::from_secs(8);
const LIVE_ARTIFACTS: usize = 6;
const MAX_VERSIONS: u32 = 200;
const MAX_VIEWERS: usize = 6;
/// How long the eventually waits for the Worker to serve again, and for a
/// site to agree with its instance.
const RECOVERY_DEADLINE: Duration = Duration::from_secs(180);
const AGREE_DEADLINE: Duration = Duration::from_secs(90);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

struct Resp {
    status: u16,
    text: String,
    json: Value,
    cookies: Vec<String>,
    location: String,
}

impl Resp {
    fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
    /// The value of cookie `name` the response sets.
    fn cookie(&self, name: &str) -> Option<String> {
        self.cookies.iter().find_map(|c| {
            let pair = c.split(';').next()?;
            let (k, v) = pair.split_once('=')?;
            (k == name && !v.is_empty()).then(|| v.to_string())
        })
    }
}

type Answer = Result<Resp, String>;

fn shown(r: &Answer) -> String {
    match r {
        Ok(r) => format!("{} {}", r.status, r.text.chars().take(300).collect::<String>()),
        Err(e) => e.clone(),
    }
}

/// Whether the link that admits viewers to a clax's site is on, as far as
/// the instance's answers say.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Link {
    On,
    Off,
    /// A change was sent and not answered.
    Unknown,
}

struct Art {
    id: String,
    /// Every token a publish to it carried, whatever came of the publish.
    tokens: HashSet<String>,
    /// n -> the token of the publish acknowledged as version n.
    acked: BTreeMap<u32, String>,
    max_acked: u32,
    known: u32,
    /// The newest acknowledged version its site has served.
    site_floor: u32,
    link: Link,
    /// Changes of the link sent so far, counted at their start and at
    /// their end: odd while one is in flight.
    link_epoch: u64,
    /// Site cookies of link viewers, each with the epoch it was made in.
    viewers: Vec<(String, u64)>,
    /// Page-view beacons sent to its site, whatever came of them.
    beacons: u64,
    delete_sent: bool,
    deleted: bool,
}

struct World {
    addr: String,
    host: String,
    origin: String,
    token: String,
    /// The owner's session cookie, as `name=value`.
    session: String,
    http: reqwest::blocking::Client,
    arts: Mutex<Vec<Art>>,
    counter: AtomicU64,
    gate: RwLock<()>,
    stopping: AtomicBool,
    eventually_on: bool,
    eventually_after: Option<Duration>,
    began: Instant,
    /// Whether this timeline opens room sockets. Half do not, so a fault
    /// that needs a room socket leaves the other half to show what else
    /// there is.
    rooms: bool,
}

fn token_of(n: u64) -> String {
    format!("[[t{n}]]")
}

fn find_token(s: &str) -> Option<String> {
    let a = s.find("[[t")?;
    let b = s[a..].find("]]")?;
    Some(s[a..a + b + 2].to_string())
}

fn page(token: &str) -> Value {
    json!({ "index.html": {
        "content": format!("<!doctype html><title>workload</title><p data-token=\"{token}\">{token}</p>"),
        "encoding": "utf8",
    }})
}

enum As<'a> {
    /// The owner's API token.
    Owner,
    /// The shell's own page, with the owner's session.
    Shell,
    /// A request with these headers and no other credential.
    With(&'a [(&'a str, String)]),
}

impl World {
    fn next(&self) -> u64 {
        self.counter.fetch_add(1, Ordering::SeqCst)
    }

    fn site_host(&self, id: &str) -> String {
        format!("{id}.{}", self.host)
    }

    fn send(&self, host: &str, who: As, method: &str, path: &str, body: Option<Value>, timeout: Duration) -> Answer {
        let m = reqwest::Method::from_bytes(method.as_bytes()).expect("a method");
        let mut req = self.http.request(m, format!("{}{}", self.addr, path)).timeout(timeout).header("Host", host);
        match who {
            As::Owner => req = req.header("Authorization", format!("Bearer {}", self.token)),
            As::Shell => {
                req = req.header("Origin", &self.origin).header("Sec-Fetch-Site", "same-origin").header("Cookie", &self.session);
            }
            As::With(headers) => {
                for (k, v) in headers {
                    req = req.header(*k, v);
                }
            }
        }
        let asked = body.as_ref().map(|b| b.to_string().chars().take(200).collect::<String>()).unwrap_or_default();
        if let Some(b) = body {
            req = req.json(&b);
        }
        match req.send() {
            Ok(r) => {
                let status = r.status().as_u16();
                let cookies = r.headers().get_all("set-cookie").iter().filter_map(|v| v.to_str().ok().map(String::from)).collect();
                let location = r.headers().get("location").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
                match r.text() {
                    Ok(text) => {
                        // miniflare's own answer when workerd's connection to
                        // it breaks (crates/clax-worker/harness.mjs), not the
                        // Worker's.
                        let simulator = status == 500 && text.contains("Network connection lost");
                        assert_sometimes!(simulator, "the simulator answers 500: its connection to the Worker was lost", &json!({ "path": path }));
                        assert_always!(
                            status != 500 || simulator,
                            "no request to the Worker is answered 500",
                            &json!({ "method": method, "host": host, "path": path, "request": asked, "response": text.chars().take(500).collect::<String>() })
                        );
                        let json = serde_json::from_str(&text).unwrap_or(Value::Null);
                        Ok(Resp { status, text, json, cookies, location })
                    }
                    Err(e) => Err(e.to_string()),
                }
            }
            Err(e) => {
                assert_reachable!("a request to the Worker times out or loses its connection", &json!({ "path": path }));
                Err(e.to_string())
            }
        }
    }

    fn app(&self, who: As, method: &str, path: &str, body: Option<Value>, timeout: Duration) -> Answer {
        self.send(&self.host, who, method, path, body, timeout)
    }

    /// A page request to a clax's site, as a link viewer's or nobody's.
    fn site(&self, id: &str, path: &str, viewer: Option<&str>) -> Answer {
        let headers: Vec<(&str, String)> = viewer.iter().map(|v| ("Cookie", format!("clax_site={v}"))).collect();
        self.send(&self.site_host(id), As::With(&headers), "GET", path, None, TIMEOUT)
    }

    /// Signs a link viewer in to a clax's site: the app host makes its
    /// code, the site host redeems it for the site cookie.
    fn sign_in(&self, id: &str) -> Result<String, String> {
        let state = format!("state{:012}", self.next());
        let host = self.site_host(id).replace(':', "%3A");
        let r = self.app(As::With(&[]), "GET", &format!("/site-signin?host={host}&next=%2F&state={state}"), None, TIMEOUT)?;
        let Some(at) = r.location.find("/_clax/session") else {
            return Err(format!("/site-signin: {} {}", r.status, r.text.chars().take(200).collect::<String>()));
        };
        let headers = [("Cookie", format!("clax_site_state={state}"))];
        let r = self.send(&self.site_host(id), As::With(&headers), "GET", &r.location[at..], None, TIMEOUT)?;
        r.cookie("clax_site").ok_or_else(|| format!("redeem: {} {}", r.status, r.text.chars().take(200).collect::<String>()))
    }

    /// Publishes a new clax and adds it to the model.
    fn create(&self) -> Result<usize, Answer> {
        let token = token_of(self.next());
        let body = json!({ "contract": "clax@1.0", "title": "workload", "files": page(&token),
                           "capabilities": { "room": { "topics": { "play": "interact", "sync": "interact" } } } });
        let r = self.app(As::Owner, "POST", "/api/artifacts", Some(body), PUBLISH_TIMEOUT);
        let made = r.as_ref().ok().filter(|r| r.ok()).and_then(|r| Some((r.json["artifact"]["id"].as_str()?.to_string(), r.json["version"]["n"].as_u64()? as u32)));
        let Some((id, n)) = made else { return Err(r) };
        let mut arts = lock(&self.arts);
        arts.push(Art {
            id,
            tokens: HashSet::from([token.clone()]),
            acked: BTreeMap::from([(n, token)]),
            max_acked: n,
            known: n,
            site_floor: 0,
            link: Link::Off,
            link_epoch: 0,
            viewers: Vec::new(),
            beacons: 0,
            delete_sent: false,
            deleted: false,
        });
        Ok(arts.len() - 1)
    }

    /// A live clax, by a draw.
    fn live(&self, which: usize) -> Option<usize> {
        let arts = lock(&self.arts);
        let live: Vec<usize> = (0..arts.len()).filter(|&i| !arts[i].delete_sent).collect();
        (!live.is_empty()).then(|| live[which % live.len()])
    }

    /// Judges what a clax's site answered a page request, against what the
    /// model held before the request was sent.
    fn judge_page(&self, art: usize, before: &Before, viewer_epoch: Option<u64>, r: &Answer, at: &str) {
        let Ok(r) = r else { return };
        let mut arts = lock(&self.arts);
        let a = &mut arts[art];
        let d = json!({ "artifact": a.id, "at": at, "status": r.status, "response": r.text.chars().take(300).collect::<String>(),
                        "link_before": format!("{:?}", before.link), "link_after": format!("{:?}", a.link),
                        "acked_before": before.max_acked, "site_floor_before": before.site_floor, "viewer": viewer_epoch.is_some() });
        let steady = before.link_epoch == a.link_epoch && before.link_epoch % 2 == 0;
        assert_always!(!(before.deleted && r.ok()), "a deleted clax's site is not served", &d);
        if viewer_epoch.is_none() {
            assert_always!(!r.ok(), "a private clax's site is not served to a visitor nobody admitted", &d);
            return;
        }
        if steady && before.link == Link::Off {
            assert_always!(!r.ok(), "a link viewer is refused once the link is off", &d);
        }
        assert_sometimes!(r.status == 401, "a link viewer's site request is refused", &json!({ "artifact": a.id }));
        if !r.ok() {
            let made_now = viewer_epoch == Some(before.link_epoch);
            if steady && before.link == Link::On && made_now && !before.delete_sent && !a.delete_sent {
                assert_always!(false, "a link viewer signed in since the link was turned on is served the site", &d);
            }
            return;
        }
        let token = find_token(&r.text);
        assert_always!(
            token.as_ref().is_some_and(|t| a.tokens.contains(t)),
            "a clax's site serves only what was published to that clax",
            &d
        );
        let Some(n) = token.and_then(|t| a.acked.iter().find(|(_, x)| **x == t).map(|(n, _)| *n)) else { return };
        assert_always!(n >= before.max_acked, "a clax's site serves no version older than one acknowledged before the request", &d);
        assert_always!(n >= before.site_floor, "a clax's site never goes back to an older version", &d);
        a.site_floor = a.site_floor.max(n);
        assert_sometimes!(n > 1, "a clax's site serves a version published after its first", &json!({ "artifact": a.id }));
    }

    fn before(&self, art: usize) -> Before {
        let arts = lock(&self.arts);
        let a = &arts[art];
        Before { link: a.link, link_epoch: a.link_epoch, max_acked: a.max_acked, site_floor: a.site_floor, deleted: a.deleted, delete_sent: a.delete_sent }
    }

    // ------------------------------------------------------------ eventually

    fn serving(&self) -> bool {
        self.app(As::Owner, "GET", "/api/artifacts", None, TIMEOUT).is_ok_and(|r| r.ok())
    }

    fn due(&self) {
        if self.eventually_after.is_some_and(|d| self.began.elapsed() > d) {
            self.eventually();
        }
    }

    fn eventually(&self) -> ! {
        if self.stopping.swap(true, Ordering::SeqCst) {
            loop {
                std::thread::sleep(Duration::from_secs(60));
            }
        }
        if let Ok(stop) = std::env::var("ANTITHESIS_STOP_FAULTS") {
            let s = std::process::Command::new(&stop).arg("3600").status();
            println!("eventually: {stop} 3600 -> {s:?}");
        }
        let _quiet = self.gate.write().unwrap_or_else(|e| e.into_inner());
        println!("eventually: faults stopped, rules quiet; waiting for the Worker");
        let began = Instant::now();
        let mut recovered = self.serving();
        while !recovered && began.elapsed() < RECOVERY_DEADLINE {
            std::thread::sleep(Duration::from_millis(500));
            recovered = self.serving();
        }
        assert_always!(recovered, "once faults stop, the Worker serves", &json!({ "waited_ms": began.elapsed().as_millis() as u64 }));
        if recovered {
            self.check_after_faults();
        }
        println!("eventually: ending the timeline");
        std::process::exit(0);
    }

    /// The instance is the record: with faults over, each clax's site must
    /// come to say what its instance says, with nothing new written to it.
    fn check_after_faults(&self) {
        let n = lock(&self.arts).len();
        for art in 0..n {
            let (id, deleted, delete_sent, link, epoch, viewers, acked) = {
                let arts = lock(&self.arts);
                let a = &arts[art];
                (a.id.clone(), a.deleted, a.delete_sent, a.link, a.link_epoch, a.viewers.clone(), a.acked.clone())
            };
            let app = self.app(As::Owner, "GET", &format!("/api/artifacts/{id}"), None, TIMEOUT * 3);
            if deleted {
                assert_always!(app.as_ref().is_ok_and(|r| r.status == 404), "once faults stop, a deleted clax stays deleted", &json!({ "artifact": id, "response": shown(&app) }));
            }
            let gone = app.as_ref().is_ok_and(|r| r.status == 404);
            let current = app.as_ref().ok().filter(|r| r.ok()).and_then(|r| r.json["artifact"]["current_version"].as_u64()).map(|c| c as u32);
            if !gone {
                assert_always!(
                    current.is_some_and(|c| c >= acked.keys().max().copied().unwrap_or(0)),
                    "once faults stop, a clax is at or past its newest acknowledged version",
                    &json!({ "artifact": id, "delete_sent": delete_sent, "response": shown(&app) })
                );
            }
            // What the instance holds as the current version's page.
            let want = current.and_then(|c| {
                let r = self.app(As::Owner, "GET", &format!("/api/artifacts/{id}/versions/{c}/files/index.html"), None, TIMEOUT * 3);
                r.ok().filter(|r| r.ok()).and_then(|r| find_token(&r.text))
            });

            // First with nothing written: a viewer of a link the instance
            // holds on must come to be served the current version; every
            // viewer of a link it holds off, and of a deleted clax, refused.
            for (viewer, made) in viewers.iter().rev().take(3) {
                // A viewer signed in under an earlier turn of the link may
                // or may not be admitted by this one.
                if !gone && link == Link::On && *made != epoch {
                    continue;
                }
                let began = Instant::now();
                let mut last = self.site(&id, "/", Some(viewer));
                let agrees = |r: &Answer| match (gone, link) {
                    (true, _) | (false, Link::Off) => r.as_ref().is_ok_and(|r| !r.ok()),
                    (false, Link::On) => r.as_ref().is_ok_and(|r| r.ok() && find_token(&r.text) == want),
                    (false, Link::Unknown) => true,
                };
                while !agrees(&last) && began.elapsed() < AGREE_DEADLINE {
                    std::thread::sleep(Duration::from_millis(500));
                    last = self.site(&id, "/", Some(viewer));
                }
                let d = json!({ "artifact": id, "link": format!("{link:?}"), "deleted": gone, "instance_current": current, "instance_token": want,
                                "site": shown(&last), "waited_ms": began.elapsed().as_millis() as u64 });
                match (gone, link) {
                    (true, _) => assert_always!(agrees(&last), "once faults stop, a deleted clax's site refuses its viewers", &d),
                    (false, Link::Off) => assert_always!(agrees(&last), "once faults stop, a site whose link is off refuses the link's viewers", &d),
                    (false, Link::On) => assert_always!(agrees(&last), "once faults stop, a clax's site comes to serve its instance's current version", &d),
                    (false, Link::Unknown) => {}
                }
            }
            let anon = self.site(&id, "/", None);
            assert_always!(anon.as_ref().is_ok_and(|r| !r.ok()), "once faults stop, a private clax's site refuses a visitor nobody admitted", &json!({ "artifact": id, "site": shown(&anon) }));
            if gone || delete_sent {
                continue;
            }

            // Then with the link turned on anew: a viewer signs in and is
            // served the current version; turned off, the viewer's next
            // request is refused.
            let on = self.app(As::Shell, "PUT", &format!("/api/hosted/artifacts/{id}/link"), Some(json!({ "access": "viewer" })), TIMEOUT * 3);
            // The same check once more by whether the timeline had room
            // sockets, so the two kinds of timeline are told apart.
            let d = json!({ "artifact": id, "response": shown(&on) });
            match self.rooms {
                true => assert_always!(on.is_ok(), "once faults stop, a link change is answered in a timeline that opened room sockets", &d),
                false => assert_always!(on.is_ok(), "once faults stop, a link change is answered in a timeline that opened no room socket", &d),
            }
            assert_always!(on.as_ref().is_ok_and(|r| r.ok()), "once faults stop, the owner turns a clax's link on", &json!({ "artifact": id, "response": shown(&on) }));
            let viewer = self.sign_in(&id);
            assert_always!(viewer.is_ok(), "once faults stop, a link viewer signs in to a clax's site", &json!({ "artifact": id, "error": viewer.as_ref().err() }));
            let Ok(viewer) = viewer else { continue };
            let read = self.site(&id, "/", Some(&viewer));
            assert_always!(
                read.as_ref().is_ok_and(|r| r.ok() && find_token(&r.text) == want),
                "once faults stop, a new link viewer is served the instance's current version",
                &json!({ "artifact": id, "instance_current": current, "instance_token": want, "site": shown(&read) })
            );
            let off = self.app(As::Shell, "PUT", &format!("/api/hosted/artifacts/{id}/link"), Some(json!({ "access": null })), TIMEOUT * 3);
            if off.as_ref().is_ok_and(|r| r.ok()) {
                let after = self.site(&id, "/", Some(&viewer));
                assert_always!(
                    after.as_ref().is_ok_and(|r| r.status == 401),
                    "once faults stop, the next site request after the link is off is refused",
                    &json!({ "artifact": id, "site": shown(&after) })
                );
            }
        }
        // A room of the first live clax, which its object serves.
        if let Some(art) = self.live(0).filter(|_| self.rooms) {
            let id = lock(&self.arts)[art].id.clone();
            self.room_round(&id, 3, 4, 2, true);
        }
    }

    // ----------------------------------------------------------------- rooms

    /// A round of a room on the app host, which the clax's own object
    /// serves: tabs of the owner's browser set presence and send messages
    /// at once, and must end up agreeing (the fleet driver's room round).
    fn room_round(&self, art: &str, tabs: usize, msgs_each: usize, presences_each: usize, after_faults: bool) {
        let patience: u64 = if after_faults { 5 } else { 1 };
        let r = self.app(As::Shell, "GET", "/api/token", None, TIMEOUT * patience as u32);
        let Some(token) = r.as_ref().ok().filter(|r| r.ok()).and_then(|r| r.json["token"].as_str().map(String::from)) else {
            assert_always!(!after_faults, "once faults stop, the owner's browser is given its token", &json!({ "response": shown(&r) }));
            return;
        };
        let name = format!("r{}", self.next());
        let mut socks: Vec<room::Sock> = Vec::new();
        for k in 0..tabs {
            let label = format!("p{:015}", self.next());
            let path = match k % 3 != 2 {
                true => format!("/api/artifacts/{art}/room?peer={label}&token={token}"),
                false => format!("/api/artifacts/{art}/room?peer={label}"),
            };
            match room::Sock::open(&self.addr, 0, &self.host, &self.origin, &self.session, &path, &label, &name) {
                Ok(s) => socks.push(s),
                Err(e) => {
                    assert_reachable!("a room socket does not open", &json!({ "artifact": art, "error": e }));
                    assert_always!(!after_faults, "once faults stop, a room socket opens", &json!({ "artifact": art, "error": e }));
                    socks.into_iter().for_each(room::Sock::close);
                    return;
                }
            }
        }
        let labels: Vec<String> = socks.iter().map(|s| s.label.clone()).collect();
        let mut joined = true;
        for s in socks.iter_mut() {
            s.send(json!({ "t": "join", "id": 1, "room": name }));
            joined &= s.pump(Instant::now() + Duration::from_secs(4 * patience), |s| s.acks.contains_key(&1));
            assert_always!(
                !s.acks.contains_key(&1) || (s.listed && s.peers.keys().all(|p| labels.contains(p))),
                "a room nobody joined before holds only the peers that joined it",
                &json!({ "artifact": art, "room": name, "socket": s.shown(), "joined": labels })
            );
        }
        let mut sent: HashMap<String, Vec<(u64, String)>> = HashMap::new();
        let mut presence: BTreeMap<String, Value> = labels.iter().map(|l| (l.clone(), json!({}))).collect();
        let mut tokens: HashSet<String> = HashSet::new();
        if joined {
            for n in 0..msgs_each.max(presences_each) {
                for s in socks.iter_mut() {
                    if n < presences_each {
                        let state = json!({ "token": token_of(self.next()), "n": n });
                        if s.send(json!({ "t": "presence", "room": name, "state": state })) {
                            presence.insert(s.label.clone(), state);
                        }
                    }
                    if n < msgs_each {
                        let (id, t) = (10 + n as u64, token_of(self.next()));
                        s.send(json!({ "t": "emit", "id": id, "room": name, "topic": "play", "data": { "token": t } }));
                        sent.entry(s.label.clone()).or_default().push((id, t.clone()));
                        tokens.insert(t);
                    }
                }
            }
            for s in socks.iter_mut() {
                let t = format!("end-{}", s.label);
                s.send(json!({ "t": "emit", "id": 2, "room": name, "topic": "sync", "data": { "token": t } }));
                sent.entry(s.label.clone()).or_default().push((2, t.clone()));
                tokens.insert(t);
            }
        }
        let ends: Vec<String> = labels.iter().map(|l| format!("end-{l}")).collect();
        let has_ends = |s: &room::Sock| ends.iter().all(|e| s.msgs.iter().any(|(_, t)| t == e)) && s.acks.contains_key(&2);
        let deadline = Instant::now() + Duration::from_secs(8 * patience);
        while joined && Instant::now() < deadline && !socks.iter().all(|s| has_ends(s) || s.closed.is_some()) {
            for s in socks.iter_mut() {
                s.pump(Instant::now() + Duration::from_millis(60), has_ends);
            }
        }
        let whole = joined && socks.iter().all(|s| has_ends(s) && s.closed.is_none() && s.resyncs == 0);
        let all = |socks: &[room::Sock]| json!({ "artifact": art, "room": name,
            "sockets": socks.iter().map(|s| { let mut v = s.shown(); v["order"] = json!(s.msgs.iter().map(|(_, t)| t.clone()).collect::<Vec<_>>()); v }).collect::<Vec<_>>() });
        for s in &socks {
            assert_always!(s.wrong.is_empty(), "a room socket is sent only what its protocol allows", &all(&socks));
            let mut seen = HashSet::new();
            assert_always!(s.msgs.iter().all(|(_, t)| seen.insert(t)), "a room message reaches a peer at most once", &all(&socks));
            assert_always!(s.msgs.iter().all(|(_, t)| tokens.contains(t)), "a room relays only the messages sent to it", &all(&socks));
            for (from, list) in &sent {
                let got: Vec<&String> = s.msgs.iter().filter(|(f, _)| f == from).map(|(_, t)| t).collect();
                let mut at = 0;
                let in_order = got.iter().all(|t| match list[at..].iter().position(|(_, x)| &x == t) {
                    Some(k) => {
                        at += k + 1;
                        true
                    }
                    None => false,
                });
                assert_always!(in_order, "a peer's room messages arrive in the order it sent them", &all(&socks));
            }
            assert_sometimes!(s.closed.is_some(), "a room socket ends before its round does", &json!({ "artifact": art, "closed": s.closed }));
        }
        assert_always!(whole || !after_faults, "once faults stop, a room round reaches every peer", &all(&socks));
        assert_sometimes!(whole, "a room round reaches every peer", &json!({ "artifact": art }));
        if !whole {
            socks.into_iter().for_each(room::Sock::close);
            return;
        }
        assert_always!(socks.iter().all(|s| s.nacks.is_empty()), "a room member's emit is not refused", &all(&socks));
        let dropped: HashSet<&String> = socks.iter().flat_map(|s| sent[&s.label].iter().filter(|(id, _)| s.acks.get(id) == Some(&true)).map(|(_, t)| t)).collect();
        assert_always!(
            socks.iter().all(|s| tokens.iter().all(|t| dropped.contains(t) || s.msgs.iter().any(|(_, x)| x == t))),
            "a room message acknowledged as relayed reaches every peer of the room",
            &all(&socks)
        );
        let order = |s: &room::Sock| s.msgs.iter().map(|(_, t)| t.clone()).collect::<Vec<_>>();
        assert_always!(socks.iter().all(|s| order(s) == order(&socks[0])), "every peer of a room gets its messages in the same order", &all(&socks));
        let agree = |socks: &[room::Sock]| socks.iter().all(|s| s.peers == presence);
        let deadline = Instant::now() + Duration::from_secs(2 * patience);
        while !agree(&socks) && Instant::now() < deadline {
            for s in socks.iter_mut() {
                s.pump(Instant::now() + Duration::from_millis(60), |_| false);
            }
        }
        if socks.iter().all(|s| s.closed.is_none() && s.resyncs == 0) {
            let mut d = all(&socks);
            d["expected"] = json!(presence);
            assert_always!(agree(&socks), "every peer of a room holds the same peers, each with the presence it set last", &d);
        }
        socks.into_iter().for_each(room::Sock::close);
    }
}

/// What the model held of a clax when a request to its site was sent.
struct Before {
    link: Link,
    link_epoch: u64,
    max_acked: u32,
    site_floor: u32,
    deleted: bool,
    delete_sent: bool,
}

fn pick(tc: &TestCase, n: usize) -> usize {
    tc.draw(gs::integers::<usize>().min_value(0).max_value(n.max(1) - 1))
}

#[hegel::concurrent_state_machine]
impl World {
    /// Publishes a new version of a clax, pinned to the newest the model
    /// knows.
    #[rule(groups = ["main"], weight = 8)]
    fn publish(&self, tc: TestCase) {
        let which = pick(&tc, 64);
        self.due();
        let _g = self.gate.read().unwrap_or_else(|e| e.into_inner());
        let Some(art) = self.live(which) else { return };
        let token = token_of(self.next());
        let (id, pin) = {
            let mut arts = lock(&self.arts);
            let a = &mut arts[art];
            if a.known >= MAX_VERSIONS {
                return;
            }
            a.tokens.insert(token.clone());
            (a.id.clone(), a.known)
        };
        let body = json!({ "title": "workload", "if_version": pin, "files": page(&token) });
        let r = self.app(As::Owner, "POST", &format!("/api/artifacts/{id}/versions"), Some(body), PUBLISH_TIMEOUT);
        let Ok(r) = r else { return };
        let mut arts = lock(&self.arts);
        let a = &mut arts[art];
        if let Some(c) = r.json["error"]["current"].as_u64() {
            a.known = a.known.max(c as u32);
        }
        if !r.ok() {
            return;
        }
        let n = r.json["version"]["n"].as_u64().unwrap_or(0) as u32;
        let d = json!({ "artifact": id, "if_version": pin, "version": n, "token": token });
        assert_always!(n == pin + 1, "a publish pinned to version N is acknowledged as version N+1", &d);
        assert_always!(a.acked.get(&n).is_none_or(|t| *t == token), "a version number is acknowledged to one publish only", &d);
        a.acked.insert(n, token);
        a.max_acked = a.max_acked.max(n);
        a.known = a.known.max(n);
    }

    /// Reads a clax's site as one of its link viewers.
    #[rule(groups = ["main"], weight = 10)]
    fn read_site(&self, tc: TestCase) {
        let (which, who) = (pick(&tc, 64), pick(&tc, 64));
        self.due();
        let _g = self.gate.read().unwrap_or_else(|e| e.into_inner());
        let Some(art) = self.live(which) else { return };
        let (id, viewer) = {
            let arts = lock(&self.arts);
            let a = &arts[art];
            (a.id.clone(), (!a.viewers.is_empty()).then(|| a.viewers[who % a.viewers.len()].clone()))
        };
        let Some((viewer, epoch)) = viewer else { return };
        let before = self.before(art);
        let r = self.site(&id, "/", Some(&viewer));
        self.judge_page(art, &before, Some(epoch), &r, "/");
    }

    /// Reads a clax's site as a visitor nobody admitted.
    #[rule(groups = ["main"], weight = 3)]
    fn read_site_as_nobody(&self, tc: TestCase) {
        let which = pick(&tc, 64);
        self.due();
        let _g = self.gate.read().unwrap_or_else(|e| e.into_inner());
        let Some(art) = self.live(which) else { return };
        let id = lock(&self.arts)[art].id.clone();
        let before = self.before(art);
        let r = self.site(&id, "/", None);
        self.judge_page(art, &before, None, &r, "/");
    }

    /// Reads one version of a clax from its site: what the version was
    /// acknowledged with, whenever it is served.
    #[rule(groups = ["main"], weight = 4)]
    fn read_site_version(&self, tc: TestCase) {
        let (which, who, back) = (pick(&tc, 64), pick(&tc, 64), pick(&tc, 6));
        self.due();
        let _g = self.gate.read().unwrap_or_else(|e| e.into_inner());
        let Some(art) = self.live(which) else { return };
        let picked = {
            let arts = lock(&self.arts);
            let a = &arts[art];
            let n = a.max_acked.saturating_sub(back as u32).max(1);
            a.acked.get(&n).and_then(|t| (!a.viewers.is_empty()).then(|| (a.id.clone(), n, t.clone(), a.viewers[who % a.viewers.len()].0.clone())))
        };
        let Some((id, n, token, viewer)) = picked else { return };
        let Ok(r) = self.site(&id, &format!("/_clax/v/{n}/"), Some(&viewer)) else { return };
        if r.ok() {
            assert_always!(
                find_token(&r.text).as_deref() == Some(token.as_str()),
                "a clax's site serves an acknowledged version with the content it was acknowledged with",
                &json!({ "artifact": id, "version": n, "token": token, "response": r.text.chars().take(300).collect::<String>() })
            );
        }
    }

    /// Turns a clax's link on and signs a viewer in, or turns it off.
    #[rule(groups = ["main"], weight = 5)]
    fn link(&self, tc: TestCase) {
        let (which, on) = (pick(&tc, 64), tc.draw(gs::weighted_booleans(0.65)));
        self.due();
        let _g = self.gate.read().unwrap_or_else(|e| e.into_inner());
        let Some(art) = self.live(which) else { return };
        let id = {
            let mut arts = lock(&self.arts);
            let a = &mut arts[art];
            // One change of a clax's link at a time, so a reader knows what
            // it may expect.
            if a.link_epoch % 2 == 1 {
                return;
            }
            a.link_epoch += 1;
            a.id.clone()
        };
        let access = if on { json!("viewer") } else { Value::Null };
        let r = self.app(As::Shell, "PUT", &format!("/api/hosted/artifacts/{id}/link"), Some(json!({ "access": access })), TIMEOUT);
        let acked = r.as_ref().is_ok_and(|r| r.ok());
        let refused = r.as_ref().is_ok_and(|r| (400..500).contains(&r.status));
        let epoch = {
            let mut arts = lock(&self.arts);
            let a = &mut arts[art];
            a.link_epoch += 1;
            a.link = match (acked, refused, on) {
                (true, _, true) => Link::On,
                (true, _, false) => Link::Off,
                (false, true, _) => a.link,
                _ => Link::Unknown,
            };
            a.link_epoch
        };
        assert_sometimes!(acked && !on, "the owner turns a clax's link off", &json!({ "artifact": id }));
        if !(acked && on) {
            return;
        }
        let viewer = self.sign_in(&id);
        assert_sometimes!(viewer.is_ok(), "a link viewer signs in to a clax's site", &json!({ "artifact": id }));
        if let Ok(v) = viewer {
            let mut arts = lock(&self.arts);
            let a = &mut arts[art];
            if a.viewers.len() >= MAX_VIEWERS {
                a.viewers.remove(0);
            }
            a.viewers.push((v, epoch));
        }
    }

    #[rule(groups = ["main"], weight = 1)]
    fn create_artifact(&self, tc: TestCase) {
        let _ = pick(&tc, 2);
        self.due();
        let _g = self.gate.read().unwrap_or_else(|e| e.into_inner());
        let live = lock(&self.arts).iter().filter(|a| !a.delete_sent).count();
        if live < LIVE_ARTIFACTS {
            let _ = self.create();
        }
    }

    /// Deletes a clax that has seen some use.
    #[rule(groups = ["main"], weight = 1)]
    fn delete_artifact(&self, tc: TestCase) {
        let (which, go) = (pick(&tc, 64), tc.draw(gs::weighted_booleans(0.08)));
        self.due();
        let _g = self.gate.read().unwrap_or_else(|e| e.into_inner());
        let Some(art) = self.live(which) else { return };
        let id = {
            let mut arts = lock(&self.arts);
            let a = &mut arts[art];
            if !go || a.max_acked < 5 {
                return;
            }
            a.delete_sent = true;
            a.id.clone()
        };
        let r = self.app(As::Owner, "DELETE", &format!("/api/artifacts/{id}"), None, PUBLISH_TIMEOUT);
        if r.as_ref().is_ok_and(|r| r.ok()) {
            lock(&self.arts)[art].deleted = true;
            assert_reachable!("a clax is deleted", &json!({ "artifact": id }));
        }
    }

    /// A deleted clax's site, and the site of an ID no clax has.
    #[rule(groups = ["main"], weight = 2)]
    fn absent_sites(&self, tc: TestCase) {
        let which = pick(&tc, 64);
        self.due();
        let _g = self.gate.read().unwrap_or_else(|e| e.into_inner());
        let picked = {
            let arts = lock(&self.arts);
            let gone: Vec<&Art> = arts.iter().filter(|a| a.deleted).collect();
            (!gone.is_empty()).then(|| {
                let a = gone[which % gone.len()];
                (a.id.clone(), a.viewers.last().map(|v| v.0.clone()))
            })
        };
        if let Some((id, viewer)) = picked {
            let r = self.site(&id, "/", viewer.as_deref());
            assert_always!(!r.as_ref().is_ok_and(|r| r.ok()), "a deleted clax's site is not served", &json!({ "artifact": id, "site": shown(&r) }));
        }
        let id = format!("zz{:010}", which);
        let r = self.site(&id, "/", None);
        assert_always!(!r.as_ref().is_ok_and(|r| r.ok()), "the site of an ID no clax has is not served", &json!({ "id": id, "site": shown(&r) }));
    }

    /// A page of a clax's site reports a view, as the runtime does when
    /// the page loads.
    #[rule(groups = ["main"], weight = 5)]
    fn view(&self, tc: TestCase) {
        let (which, who) = (pick(&tc, 64), pick(&tc, 64));
        self.due();
        let _g = self.gate.read().unwrap_or_else(|e| e.into_inner());
        let Some(art) = self.live(which) else { return };
        let picked = {
            let mut arts = lock(&self.arts);
            let a = &mut arts[art];
            (!a.viewers.is_empty()).then(|| {
                a.beacons += 1;
                (a.id.clone(), a.viewers[who % a.viewers.len()].0.clone(), a.max_acked)
            })
        };
        let Some((id, viewer, version)) = picked else { return };
        let host = self.site_host(&id);
        let headers = [
            ("Cookie", format!("clax_site={viewer}")),
            ("Origin", format!("http://{host}")),
            ("User-Agent", "Mozilla/5.0 (X11; Linux x86_64; rv:127.0) Gecko/20100101 Firefox/127.0".to_string()),
        ];
        let r = self.send(&host, As::With(&headers), "POST", "/_clax/api/analytics", Some(json!({ "file": "index.html", "version": version })), TIMEOUT);
        assert_sometimes!(r.as_ref().is_ok_and(|r| r.ok()), "a page view is taken by a clax's site", &json!({ "artifact": id, "response": shown(&r) }));
    }

    /// The page views the instance counts for a clax: never more than the
    /// views its site was sent.
    #[rule(groups = ["main"], weight = 2)]
    fn views(&self, tc: TestCase) {
        let which = pick(&tc, 64);
        self.due();
        let _g = self.gate.read().unwrap_or_else(|e| e.into_inner());
        let Some(art) = self.live(which) else { return };
        let id = lock(&self.arts)[art].id.clone();
        let Ok(r) = self.app(As::Owner, "GET", &format!("/api/artifacts/{id}/analytics"), None, TIMEOUT) else { return };
        let Some(views) = r.json["totals"]["views"].as_u64().filter(|_| r.ok()) else { return };
        let sent = lock(&self.arts)[art].beacons;
        assert_always!(views <= sent, "a clax's page views are no more than the views its site was sent", &json!({ "artifact": id, "views": views, "sent": sent }));
        assert_sometimes!(views > 0, "a clax's page views reach its instance", &json!({ "artifact": id }));
    }

    #[rule(groups = ["main"], weight = 3)]
    fn room(&self, tc: TestCase) {
        let (which, tabs, msgs, presences) = (pick(&tc, 64), 2 + pick(&tc, 3), 1 + pick(&tc, 5), pick(&tc, 4));
        self.due();
        let _g = self.gate.read().unwrap_or_else(|e| e.into_inner());
        if !self.rooms {
            return;
        }
        let Some(art) = self.live(which) else { return };
        let id = lock(&self.arts)[art].id.clone();
        self.room_round(&id, tabs, msgs, presences, false);
    }

    #[rule(groups = ["main"])]
    fn eventually_rule(&self, tc: TestCase) {
        let go = tc.draw(gs::weighted_booleans(0.001));
        if go && self.eventually_on && self.began.elapsed() > Duration::from_secs(5) {
            self.eventually();
        }
    }
}

fn until<T>(what: &str, mut step: impl FnMut() -> Result<T, String>) -> T {
    let mut last = String::new();
    loop {
        match step() {
            Ok(v) => {
                println!("setup: {what}: done");
                return v;
            }
            Err(e) => {
                if e != last {
                    println!("setup: waiting for {what}: {e}");
                    last = e;
                }
                std::thread::sleep(Duration::from_millis(250));
            }
        }
    }
}

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"))
}

fn start() -> World {
    let host = env("WORKER_HOST");
    let http = reqwest::blocking::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(2))
        .pool_idle_timeout(Duration::from_secs(5))
        .build()
        .expect("an HTTP client");
    let mut w = World {
        addr: env("WORKER"),
        origin: format!("http://{host}"),
        host,
        token: env("CLAX_TOKEN"),
        session: String::new(),
        http,
        arts: Mutex::new(Vec::new()),
        counter: AtomicU64::new(1),
        gate: RwLock::new(()),
        stopping: AtomicBool::new(false),
        eventually_on: std::env::var("DRIVER_EVENTUALLY").as_deref() != Ok("off"),
        eventually_after: std::env::var("DRIVER_EVENTUALLY_AFTER_SECS").ok().and_then(|s| s.parse().ok()).map(Duration::from_secs),
        began: Instant::now(),
        rooms: true,
    };
    until("the Worker to answer", || {
        let r = w.app(As::With(&[]), "GET", "/api/hosted/me", None, Duration::from_secs(30));
        if r.as_ref().is_ok_and(|r| r.status < 500) { Ok(()) } else { Err(shown(&r)) }
    });
    let secret = env("SETUP_SECRET");
    w.session = until("the owner to be set up", || {
        let headers = [("Origin", w.origin.clone()), ("Sec-Fetch-Site", "same-origin".to_string())];
        let r = w.app(As::With(&headers), "POST", "/api/hosted/setup", Some(json!({ "secret": secret, "name": "Workload Owner" })), Duration::from_secs(30));
        match &r {
            Ok(x) if x.ok() => x.cookies.iter().find_map(|c| c.split(';').next().filter(|p| p.contains("clax_session=")).map(String::from)).ok_or_else(|| shown(&r)),
            _ => Err(shown(&r)),
        }
    });
    // The system serves the workload: a clax, its link, a viewer, its page.
    for _ in 0..2 {
        let art = until("a clax to be published", || w.create().map_err(|r| shown(&r)));
        let id = lock(&w.arts)[art].id.clone();
        until(&format!("{id}'s link to be on"), || {
            let r = w.app(As::Shell, "PUT", &format!("/api/hosted/artifacts/{id}/link"), Some(json!({ "access": "viewer" })), Duration::from_secs(30));
            if r.as_ref().is_ok_and(|r| r.ok()) { Ok(()) } else { Err(shown(&r)) }
        });
        let viewer = until(&format!("a viewer to sign in to {id}'s site"), || w.sign_in(&id));
        until(&format!("{id}'s site to serve its page"), || {
            let r = w.site(&id, "/", Some(&viewer));
            if r.as_ref().is_ok_and(|r| r.ok() && find_token(&r.text).is_some()) { Ok(()) } else { Err(shown(&r)) }
        });
        let mut arts = lock(&w.arts);
        arts[art].link = Link::On;
        arts[art].viewers.push((viewer, 0));
    }
    w
}

#[hegel::main(phases = [hegel::Phase::Generate])]
fn main(tc: TestCase) {
    antithesis_sdk::antithesis_init();
    let mut w = start();
    antithesis_sdk::lifecycle::setup_complete(&json!({ "worker": w.addr }));
    println!("setup: complete; waiting for /workload-active");
    while !std::path::Path::new("/workload-active").exists() {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_reachable!("the workload starts", &json!({}));
    println!("the workload starts");
    w.began = Instant::now();
    w.rooms = tc.draw(gs::booleans());
    assert_sometimes!(w.rooms, "a timeline opens room sockets", &json!({}));
    assert_sometimes!(!w.rooms, "a timeline opens no room socket", &json!({}));
    println!("rooms: {}", w.rooms);
    hegel::stateful::machine(w).steps(i64::MAX).min_concurrency(2).max_concurrency(6).run_concurrent(tc);
}
