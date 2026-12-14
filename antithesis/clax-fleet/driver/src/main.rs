//! The Antithesis workload driver for `clax-fleet` (antithesis/README.md).
//!
//! One hegel concurrent state machine, run as one test case. Each rule sends
//! one request to a hosted instance through a drawn pod and records its
//! outcome in a model; the assertions judge every response against what the
//! model allows. A request whose outcome is unknown (a timeout, a lost
//! connection, a 5xx) may or may not have taken effect, and is kept as such.

mod room;

use antithesis_instrumentation as _;
use antithesis_sdk::{
    assert_always, assert_reachable, assert_sometimes, assert_sometimes_greater_than,
    assert_unreachable,
};
use hegel::TestCase;
use hegel::generators as gs;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, RwLock};
use std::time::{Duration, Instant};

/// A request to a pod that does not answer costs this long, not a stalled
/// round.
const TIMEOUT: Duration = Duration::from_secs(3);
/// A publish writes files before it commits, so it gets longer.
const PUBLISH_TIMEOUT: Duration = Duration::from_secs(6);
/// Live artifacts the workload keeps per instance.
const ARTIFACTS_PER_INSTANCE: usize = 4;
/// An artifact stops taking publishes here, so the model stays bounded.
const MAX_VERSIONS: u32 = 300;
const DOCS_PER_ARTIFACT: usize = 3;
const MAX_THREADS: usize = 12;
const MAX_COMMENTS: usize = 24;
const AGENTS_PER_INSTANCE: usize = 2;
/// How long the eventually waits for every pod and instance to serve again.
const RECOVERY_DEADLINE: Duration = Duration::from_secs(180);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------- the system

struct Agent {
    token: String,
    /// Its session's ID and the secret that proves it.
    session: Mutex<(String, String)>,
}

struct Instance {
    name: String,
    /// The `Host` its public origin names.
    host: String,
    origin: String,
    secret: String,
    /// The pod (by index) whose volume keeps it.
    shard: usize,
    /// The owner's session cookie, as `name=value`.
    cookie: String,
    agents: Vec<Agent>,
}

#[derive(Clone, Copy)]
enum Auth {
    None,
    /// The owner's browser: the session cookie, and `Origin` on writes.
    Owner,
    /// One of the owner's agent tokens, with its session.
    Agent(usize),
}

enum Body {
    None,
    Json(Value),
    Form(Vec<(&'static str, String)>),
}

struct Resp {
    status: u16,
    text: String,
    json: Value,
}

impl Resp {
    fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
    fn code(&self) -> &str {
        self.json["error"]["code"].as_str().unwrap_or("")
    }
}

/// Whether a write took effect, as far as its response says.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Applied {
    Yes,
    No,
    Unknown,
}

fn applied(r: &Result<Resp, String>) -> Applied {
    match r {
        Err(_) => Applied::Unknown,
        Ok(r) if r.ok() => Applied::Yes,
        // The server gave up on the request, which may still finish.
        Ok(r) if r.status == 408 => Applied::Unknown,
        Ok(r) if (400..500).contains(&r.status) => Applied::No,
        // The fleet's own 503 is answered before any instance sees the
        // request.
        Ok(r) if r.status == 503 && r.text.starts_with("this Clax instance is unavailable") => {
            Applied::No
        }
        Ok(_) => Applied::Unknown,
    }
}

// ----------------------------------------------------------------- the model

/// One publish the driver sent, by the token its `index.html` carries.
struct Publish {
    art: usize,
    if_version: u32,
    key: String,
    /// The agent token that sent it: the instance keeps an idempotency key
    /// for the token that used it, so only that token replays it.
    agent: usize,
    acked: Option<u32>,
    outcome: Applied,
    /// A replay by its idempotency key was answered `conflict`: the first
    /// send never made a version, and never will.
    replay_conflict: bool,
}

#[derive(Default)]
struct Doc {
    /// token -> the version its write was acknowledged with.
    writes: HashMap<String, Option<u64>>,
    acked: BTreeMap<u64, String>,
    max_acked: u64,
    known: u64,
    /// Pins of acknowledged writes: no two writes pinned to one version of
    /// a document both succeed.
    pins: HashSet<u64>,
}

struct Thread {
    id: String,
    /// Tokens of comments the instance acknowledged.
    comments: Vec<String>,
}

#[derive(PartialEq, Clone, Copy)]
enum Deleted {
    No,
    Sent,
    Acked,
}

struct Art {
    inst: usize,
    id: String,
    /// n -> the token of the publish acknowledged as version n.
    acked: BTreeMap<u32, String>,
    max_acked: u32,
    /// The newest version any response named.
    known: u32,
    /// Tokens of publishes whose outcome is unknown.
    pending: Vec<String>,
    deleted: Deleted,
    docs: Vec<Doc>,
    threads: Vec<Thread>,
}

#[derive(Default)]
struct Model {
    arts: Vec<Art>,
    publishes: HashMap<String, Publish>,
    /// started_at of each instance's process, as last seen.
    started: HashMap<usize, String>,
}

impl Model {
    fn live(&self, inst: usize) -> Vec<usize> {
        (0..self.arts.len())
            .filter(|&i| self.arts[i].inst == inst && self.arts[i].deleted == Deleted::No)
            .collect()
    }
}

struct World {
    pods: Vec<String>,
    admin: Vec<String>,
    insts: Vec<Instance>,
    http: reqwest::blocking::Client,
    model: Mutex<Model>,
    counter: AtomicU64,
    /// Rules hold it shared while they act; the eventually takes it whole,
    /// so it checks a quiet system.
    gate: RwLock<()>,
    stopping: AtomicBool,
    eventually_on: bool,
    /// The local loop's direct call: an eventually after this long of
    /// workload, whatever the draws decide.
    eventually_after: Option<Duration>,
    began: Instant,
}

fn token_of(n: u64) -> String {
    format!("[[t{n}]]")
}

/// The token in a page or a document the driver wrote.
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

impl World {
    /// Runs the eventually the local loop asked for, once its time has come.
    fn due(&self) {
        if self.eventually_after.is_some_and(|d| self.began.elapsed() > d) {
            self.eventually();
        }
    }

    fn next(&self) -> u64 {
        self.counter.fetch_add(1, Ordering::SeqCst)
    }

    #[allow(clippy::too_many_arguments)]
    fn call(
        &self,
        pod: usize,
        inst: usize,
        auth: Auth,
        method: &str,
        path: &str,
        body: Body,
        key: Option<&str>,
        timeout: Duration,
    ) -> Result<Resp, String> {
        let i = &self.insts[inst];
        self.send(pod, &i.host, &i.origin, Some(i), auth, method, path, body, key, timeout)
    }

    #[allow(clippy::too_many_arguments)]
    fn send(
        &self,
        pod: usize,
        host: &str,
        origin: &str,
        inst: Option<&Instance>,
        auth: Auth,
        method: &str,
        path: &str,
        body: Body,
        key: Option<&str>,
        timeout: Duration,
    ) -> Result<Resp, String> {
        let m = reqwest::Method::from_bytes(method.as_bytes()).expect("a method");
        let write = !matches!(method, "GET" | "HEAD");
        let mut req = self
            .http
            .request(m, format!("{}{}", self.pods[pod], path))
            .timeout(timeout)
            .header("Host", host);
        match (auth, inst) {
            (Auth::Owner, Some(i)) => {
                req = req.header("Cookie", &i.cookie);
                if write {
                    req = req.header("Origin", origin);
                }
            }
            (Auth::Agent(a), Some(i)) => {
                let a = &i.agents[a % i.agents.len()];
                let (id, secret) = lock(&a.session).clone();
                req = req
                    .header("Authorization", format!("Bearer {}", a.token))
                    .header("X-Clax-Session", id)
                    .header("X-Clax-Session-Secret", secret);
            }
            _ => {}
        }
        if let Some(k) = key {
            req = req.header("Idempotency-Key", k);
        }
        let shown = match &body {
            Body::Json(v) => v.to_string().chars().take(300).collect::<String>(),
            _ => String::new(),
        };
        req = match body {
            Body::None => req,
            Body::Json(v) => req.json(&v),
            Body::Form(fields) => {
                let mut f = reqwest::blocking::multipart::Form::new();
                for (k, v) in fields {
                    f = f.text(k, v);
                }
                req.multipart(f)
            }
        };
        let sent = req.send().and_then(|r| {
            let status = r.status().as_u16();
            r.text().map(|t| (status, t))
        });
        let owner = inst.map(|i| i.shard);
        match sent {
            Ok((status, text)) => {
                // The two 500s the first runs found each have an assertion of
                // their own, so that another kind is not lost among them.
                let d = json!({ "method": method, "path": path, "host": host, "pod": pod,
                                "request": shown, "response": text.chars().take(500).collect::<String>() });
                let fails = status == 500;
                let stopping = fails && text.contains("storage task failed");
                let deleted = fails && text.contains("storage error: NotFound");
                assert_always!(!stopping, "no request to an instance that is stopping is answered 500", &d);
                assert_always!(!deleted, "no publish that races its artifact's delete is answered 500", &d);
                assert_always!(!fails || stopping || deleted, "no request is answered 500", &d);
                assert_sometimes!(
                    status == 502,
                    "a request gets 502: the owning shard did not answer the forward",
                    &json!({ "path": path, "pod": pod })
                );
                assert_sometimes!(
                    status == 503,
                    "a request gets 503: its instance is unavailable",
                    &json!({ "path": path, "pod": pod })
                );
                assert_sometimes!(
                    (200..300).contains(&status) && owner.is_some_and(|o| o != pod),
                    "a request is served through the pod that does not own its instance",
                    &json!({ "path": path, "pod": pod })
                );
                let json = serde_json::from_str(&text).unwrap_or(Value::Null);
                Ok(Resp { status, text, json })
            }
            Err(e) => {
                assert_reachable!(
                    "a request times out or loses its connection",
                    &json!({ "path": path, "pod": pod, "error": e.to_string() })
                );
                Err(e.to_string())
            }
        }
    }

    /// Starts a new session for an agent token whose session ended.
    fn renew_session(&self, pod: usize, inst: usize, agent: usize) -> bool {
        let i = &self.insts[inst];
        let a = &i.agents[agent % i.agents.len()];
        let r = self
            .http
            .post(format!("{}/api/sessions", self.pods[pod]))
            .timeout(TIMEOUT)
            .header("Host", &i.host)
            .header("Authorization", format!("Bearer {}", a.token))
            .json(&json!({ "harness": "claude",
                           "harness_session_id": format!("driver-{}", self.next()),
                           "cwd": "/driver" }))
            .send()
            .and_then(|r| r.json::<Value>());
        let made = r.ok().and_then(|v| {
            Some((v["session"]["id"].as_str()?.to_string(), v["session_secret"].as_str().unwrap_or("").to_string()))
        });
        match made {
            Some(s) => {
                *lock(&a.session) = s;
                true
            }
            None => false,
        }
    }

    /// Renews the agent's session when `r` says it is gone.
    fn mind_session(&self, pod: usize, inst: usize, auth: Auth, r: &Result<Resp, String>) {
        if let (Auth::Agent(a), Ok(r)) = (auth, r)
            && matches!(r.code(), "unknown_session" | "no_session" | "foreign_session" | "invalid_session_proof")
        {
            self.renew_session(pod, inst, a);
        }
    }

    // ------------------------------------------------------------- publishes

    /// Records what a publish's response says, and checks it.
    fn record_publish(&self, token: &str, r: &Result<Resp, String>, replay: bool) {
        let mut m = lock(&self.model);
        let m = &mut *m;
        let (art, if_version) = {
            let p = &m.publishes[token];
            (p.art, p.if_version)
        };
        let outcome = applied(r);
        let a = &mut m.arts[art];
        a.pending.retain(|t| t != token);
        match r {
            Ok(r) if r.ok() => {
                let n = r.json["version"]["n"].as_u64().unwrap_or(0) as u32;
                let d = json!({ "artifact": a.id, "token": token, "if_version": if_version,
                                "version": n, "replay": replay });
                assert_always!(
                    n == if_version + 1,
                    "a publish pinned to version N is acknowledged as version N+1",
                    &d
                );
                let other = a.acked.get(&n).filter(|t| t.as_str() != token).cloned();
                assert_always!(
                    other.is_none(),
                    "a version number is acknowledged to one publish only",
                    &json!({ "artifact": a.id, "version": n, "token": token, "other": other })
                );
                assert_always!(
                    !m.publishes[token].replay_conflict,
                    "a publish refused as a conflict on replay is never acknowledged later",
                    &d
                );
                assert_sometimes!(
                    replay,
                    "a replay by idempotency key is acknowledged after an unknown outcome",
                    &d
                );
                a.acked.entry(n).or_insert_with(|| token.to_string());
                a.max_acked = a.max_acked.max(n);
                a.known = a.known.max(n);
                assert_sometimes_greater_than!(
                    a.max_acked,
                    20,
                    "an artifact reaches more than twenty versions",
                    &json!({ "artifact": a.id })
                );
                let p = m.publishes.get_mut(token).expect("the publish");
                p.acked = Some(n);
                p.outcome = Applied::Yes;
            }
            Ok(r) => {
                let code = r.code().to_string();
                let d = json!({ "artifact": a.id, "token": token, "if_version": if_version,
                                "status": r.status, "response": r.text.chars().take(400).collect::<String>() });
                if code == "version_present" {
                    assert_unreachable!(
                        "a publish is refused because a version's directory holds content no version records",
                        &d
                    );
                }
                if code == "conflict" {
                    let current = r.json["error"]["current"].as_u64().map(|c| c as u32);
                    assert_always!(
                        current != Some(if_version),
                        "a publish conflict names a current version other than the pinned one",
                        &d
                    );
                    assert_sometimes!(true, "a publish pinned to a stale version is refused", &d);
                    if let Some(c) = current {
                        a.known = a.known.max(c);
                    }
                    if replay && m.publishes[token].acked.is_none() {
                        m.publishes.get_mut(token).expect("the publish").replay_conflict = true;
                    }
                }
                let p = m.publishes.get_mut(token).expect("the publish");
                if p.acked.is_none() {
                    // A replay's refusal says only that this send did
                    // nothing, unless it is the conflict the key's own
                    // token gets: then the first send made no version.
                    p.outcome = if replay && code != "conflict" { Applied::Unknown } else { outcome };
                    if p.outcome == Applied::Unknown {
                        m.arts[art].pending.push(token.to_string());
                    }
                }
            }
            Err(_) => {
                let p = m.publishes.get_mut(token).expect("the publish");
                if p.acked.is_none() {
                    p.outcome = Applied::Unknown;
                    a.pending.push(token.to_string());
                }
            }
        }
    }

    /// Checks the content a read of version `n` returned.
    fn check_content(&self, art: usize, n: u32, body: &str, acked_before: Option<&str>, at: &str) {
        let m = lock(&self.model);
        let a = &m.arts[art];
        let found = find_token(body);
        let p = found.as_ref().and_then(|t| m.publishes.get(t));
        let d = json!({ "artifact": a.id, "version": n, "found": found, "acked": acked_before,
                        "if_version": p.map(|p| p.if_version), "outcome": p.map(|p| format!("{:?}", p.outcome)),
                        "at": at, "body": body.chars().take(300).collect::<String>() });
        assert_always!(
            p.is_some_and(|p| p.art == art && p.if_version + 1 == n),
            "a version holds the content of a publish pinned to the version before it",
            &d
        );
        assert_always!(
            acked_before.is_none_or(|t| found.as_deref() == Some(t)),
            "an acknowledged version keeps the content it was acknowledged with",
            &d
        );
        assert_always!(
            p.is_none_or(|p| p.outcome != Applied::No && !p.replay_conflict),
            "a refused publish makes no version",
            &d
        );
        assert_sometimes!(
            p.is_some_and(|p| p.acked.is_none()),
            "a publish with an unknown outcome is found to have made a version",
            &d
        );
    }

    // ------------------------------------------------------------ eventually

    fn pod_ready(&self, pod: usize) -> bool {
        self.http
            .get(format!("{}/readyz", self.admin[pod]))
            .timeout(TIMEOUT)
            .send()
            .is_ok_and(|r| r.status().is_success())
    }

    fn instance_serves(&self, pod: usize, inst: usize) -> bool {
        self.call(pod, inst, Auth::None, "GET", "/healthz", Body::None, None, TIMEOUT)
            .is_ok_and(|r| r.ok())
    }

    fn all_serving(&self) -> bool {
        (0..self.pods.len()).all(|p| {
            self.pod_ready(p) && (0..self.insts.len()).all(|i| self.instance_serves(p, i))
        })
    }

    /// Stops faults for good, waits for the fleet, checks what must hold
    /// once faults stop, and ends the timeline.
    fn eventually(&self) -> ! {
        if self.stopping.swap(true, Ordering::SeqCst) {
            // Another eventually runs; it ends the process.
            loop {
                std::thread::sleep(Duration::from_secs(60));
            }
        }
        if let Ok(stop) = std::env::var("ANTITHESIS_STOP_FAULTS") {
            let s = std::process::Command::new(&stop).arg("3600").status();
            println!("eventually: {stop} 3600 -> {s:?}");
        }
        let _quiet = self.gate.write().unwrap_or_else(|e| e.into_inner());
        println!("eventually: faults stopped, rules quiet; waiting for the fleet");
        let began = Instant::now();
        let mut recovered = self.all_serving();
        while !recovered && began.elapsed() < RECOVERY_DEADLINE {
            std::thread::sleep(Duration::from_millis(500));
            recovered = self.all_serving();
        }
        println!("eventually: assertions start (recovered: {recovered})");
        assert_always!(
            recovered,
            "once faults stop, every pod is ready and serves every instance",
            &json!({ "waited_ms": began.elapsed().as_millis() as u64 })
        );
        if recovered {
            self.check_after_faults();
        }
        println!("eventually: ending the timeline");
        std::process::exit(0);
    }

    fn check_after_faults(&self) {
        let arts: Vec<(usize, usize, String, BTreeMap<u32, String>, u32, Deleted)> = {
            let m = lock(&self.model);
            m.arts
                .iter()
                .enumerate()
                .map(|(i, a)| (i, a.inst, a.id.clone(), a.acked.clone(), a.max_acked, a.deleted))
                .collect()
        };
        for (art, inst, id, acked, max_acked, deleted) in arts {
            let pod = art % self.pods.len();
            let got = self.call(pod, inst, Auth::Agent(0), "GET", &format!("/api/artifacts/{id}"), Body::None, None, TIMEOUT);
            self.mind_session(pod, inst, Auth::Agent(0), &got);
            let got = match got {
                Ok(r) if r.code().ends_with("_session") => self.call(pod, inst, Auth::Agent(0), "GET", &format!("/api/artifacts/{id}"), Body::None, None, TIMEOUT),
                r => r,
            };
            let d = json!({ "artifact": id, "max_acked": max_acked,
                            "response": got.as_ref().map(|r| format!("{} {}", r.status, r.text.chars().take(300).collect::<String>())).unwrap_or_else(|e| e.clone()) });
            if deleted == Deleted::Acked {
                assert_always!(
                    got.as_ref().is_ok_and(|r| r.status == 404),
                    "once faults stop, a deleted artifact stays deleted",
                    &d
                );
                continue;
            }
            if deleted == Deleted::Sent {
                continue;
            }
            let current = got.as_ref().ok().filter(|r| r.ok()).and_then(|r| r.json["artifact"]["current_version"].as_u64());
            assert_always!(
                current.is_some_and(|c| c as u32 >= max_acked),
                "once faults stop, an artifact is at or past its newest acknowledged version",
                &d
            );
            let Some(current) = current.map(|c| c as u32) else { continue };
            for (n, token) in acked.iter().rev().take(40) {
                let r = self.call(pod, inst, Auth::Owner, "GET", &format!("/api/artifacts/{id}/versions/{n}/files/index.html"), Body::None, None, TIMEOUT);
                assert_always!(
                    r.as_ref().is_ok_and(|r| r.ok() && find_token(&r.text).as_deref() == Some(token)),
                    "once faults stop, every acknowledged version is served with its content",
                    &json!({ "artifact": id, "version": n, "token": token,
                             "response": r.as_ref().map(|r| format!("{} {}", r.status, r.text.chars().take(300).collect::<String>())).unwrap_or_else(|e| e.clone()) })
                );
            }
            // A new publish at the current version must be taken: nothing a
            // fault left behind may block the artifact.
            let token = token_of(self.next());
            let key = format!("k-{token}");
            lock(&self.model).publishes.insert(token.clone(), Publish { art, if_version: current, key: key.clone(), agent: 0, acked: None, outcome: Applied::Unknown, replay_conflict: false });
            let body = json!({ "title": "workload", "if_version": current, "files": page(&token) });
            let r = self.call(pod, inst, Auth::Agent(0), "POST", &format!("/api/artifacts/{id}/versions"), Body::Json(body), Some(&key), PUBLISH_TIMEOUT * 5);
            // The refusal a killed publish leaves behind has the assertion
            // of record_publish; this one is for any other.
            assert_always!(
                r.as_ref().is_ok_and(|r| r.ok() || r.code() == "version_present"),
                "once faults stop, an artifact takes a publish pinned to its current version",
                &json!({ "artifact": id, "if_version": current,
                         "response": r.as_ref().map(|r| format!("{} {}", r.status, r.text.chars().take(400).collect::<String>())).unwrap_or_else(|e| e.clone()) })
            );
            self.record_publish(&token, &r, false);
        }
        // A room of each instance, with nothing in its way.
        for inst in 0..self.insts.len() {
            let art = {
                let m = lock(&self.model);
                m.live(inst).first().map(|&a| m.arts[a].id.clone())
            };
            let Some(art) = art else { continue };
            let socks = (0..3).map(|k| (k % self.pods.len(), k != 2)).collect();
            self.room_round(inst, &art, &RoomPlan { socks, msgs_each: 4, presences_each: 2 }, true);
        }
    }
}

// ------------------------------------------------------------------ rooms

/// What one room round sends: for each socket the pod it goes through and
/// whether it carries the owner's token (the `admin` level; without it the
/// owner's browser is at `interact`), and how much each sends.
struct RoomPlan {
    socks: Vec<(usize, bool)>,
    msgs_each: usize,
    presences_each: usize,
}

impl World {
    /// Opens several sockets on one new named room of an artifact, as tabs
    /// of the owner's browser, has each set presence and send messages at
    /// once, and checks what every tab ends up holding. A round judges
    /// itself only when its last messages reached every tab: a room is
    /// lossy when a socket dies or falls behind, by design.
    fn room_round(&self, inst: usize, art: &str, plan: &RoomPlan, after_faults: bool) {
        let i = &self.insts[inst];
        let patience: u64 = if after_faults { 5 } else { 1 };
        let r = self.call(plan.socks[0].0, inst, Auth::Owner, "GET", "/api/token", Body::None, None, TIMEOUT * patience as u32);
        let Some(token) = r.as_ref().ok().filter(|r| r.ok()).and_then(|r| r.json["token"].as_str().map(String::from)) else {
            assert_always!(!after_faults, "once faults stop, the owner's browser is given its token", &json!({ "response": describe(&r) }));
            return;
        };
        let name = format!("r{}", self.next());
        let mut socks: Vec<room::Sock> = Vec::new();
        for &(pod, with_token) in &plan.socks {
            let label = format!("p{:015}", self.next());
            let path = match with_token {
                true => format!("/api/artifacts/{art}/room?peer={label}&token={token}"),
                false => format!("/api/artifacts/{art}/room?peer={label}"),
            };
            let began = Instant::now();
            let s = loop {
                let s = room::Sock::open(&self.pods[pod], pod, &i.host, &i.origin, &i.cookie, &path, &label, &name);
                // Sockets a fault cut count against the browser's cap until
                // their pod notices.
                if s.is_ok() || !after_faults || began.elapsed() > Duration::from_secs(90) {
                    break s;
                }
                std::thread::sleep(Duration::from_millis(500));
            };
            match s {
                Ok(s) => socks.push(s),
                Err(e) => {
                    assert_reachable!("a room socket does not open", &json!({ "artifact": art, "pod": pod, "error": e }));
                    assert_always!(!after_faults, "once faults stop, a room socket opens", &json!({ "artifact": art, "pod": pod, "error": e }));
                    socks.into_iter().for_each(room::Sock::close);
                    return;
                }
            }
        }
        let labels: Vec<String> = socks.iter().map(|s| s.label.clone()).collect();
        assert_sometimes!(
            socks.iter().any(|s| s.pod != i.shard) && socks.iter().any(|s| s.pod == i.shard),
            "a room has peers through the pod that owns it and through the other",
            &json!({ "artifact": art })
        );

        // Each tab joins the room, one after the other.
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
        assert_always!(joined || !after_faults, "once faults stop, a room socket's join is acknowledged", &json!({ "artifact": art, "room": name, "sockets": socks.iter().map(room::Sock::shown).collect::<Vec<_>>() }));

        // Every tab sends at once: nothing is read until all is written.
        let mut sent: HashMap<String, Vec<(u64, String)>> = HashMap::new();
        let mut presence: BTreeMap<String, Value> = labels.iter().map(|l| (l.clone(), json!({}))).collect();
        let mut tokens: HashSet<String> = HashSet::new();
        if joined {
            for n in 0..plan.msgs_each.max(plan.presences_each) {
                for s in socks.iter_mut() {
                    if n < plan.presences_each {
                        let state = json!({ "token": token_of(self.next()), "n": n });
                        if s.send(json!({ "t": "presence", "room": name, "state": state })) {
                            presence.insert(s.label.clone(), state);
                        }
                    }
                    if n < plan.msgs_each {
                        let (id, t) = (10 + n as u64, token_of(self.next()));
                        s.send(json!({ "t": "emit", "id": id, "room": name, "topic": "play", "data": { "token": t } }));
                        sent.entry(s.label.clone()).or_default().push((id, t.clone()));
                        tokens.insert(t);
                    }
                }
            }
            // Its last message: a tab that holds every tab's has been sent
            // all that came before them.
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
        let all = |socks: &[room::Sock]| json!({ "artifact": art, "room": name, "instance": i.name,
                             "sockets": socks.iter().map(|s| { let mut v = s.shown(); v["order"] = json!(s.msgs.iter().map(|(_, t)| t.clone()).collect::<Vec<_>>()); v }).collect::<Vec<_>>() });

        // Whatever happened to the round.
        for s in &socks {
            assert_always!(s.wrong.is_empty(), "a room socket is sent only what its protocol allows", &all(&socks));
            let mut seen = HashSet::new();
            assert_always!(s.msgs.iter().all(|(_, t)| seen.insert(t)), "a room message reaches a peer at most once", &all(&socks));
            assert_always!(s.msgs.iter().all(|(_, t)| tokens.contains(t)), "a room relays only the messages sent to it", &all(&socks));
            assert_always!(
                s.msgs.iter().all(|(from, t)| sent.get(from).is_some_and(|v| v.iter().any(|(_, x)| x == t))),
                "a room message names the peer that sent it",
                &all(&socks)
            );
            for (from, list) in &sent {
                let got: Vec<&String> = s.msgs.iter().filter(|(f, _)| f == from).map(|(_, t)| t).collect();
                let mut at = 0;
                let in_order = got.iter().all(|t| match list[at..].iter().position(|(_, x)| &x == t) {
                    Some(k) => { at += k + 1; true }
                    None => false,
                });
                assert_always!(in_order, "a peer's room messages arrive in the order it sent them", &all(&socks));
            }
            assert_sometimes!(s.closed.as_deref().is_some_and(|c| c.starts_with("1001")), "a room socket is closed because its instance stops", &json!({ "artifact": art }));
            assert_sometimes!(s.closed.as_deref().is_some_and(|c| c.starts_with("4403")), "a room socket is closed because its artifact is gone", &json!({ "artifact": art }));
            assert_sometimes!(s.closed.as_deref().is_some_and(|c| c.starts_with("read") || c.starts_with("write")), "a room socket loses its connection", &json!({ "artifact": art }));
        }
        assert_always!(whole || !after_faults, "once faults stop, a room round reaches every peer", &all(&socks));
        assert_sometimes!(whole, "a room round reaches every peer", &json!({ "artifact": art }));
        if !whole {
            socks.into_iter().for_each(room::Sock::close);
            return;
        }

        // The round reached every tab: they must agree.
        assert_always!(socks.iter().all(|s| s.nacks.is_empty()), "a room member's emit is not refused", &all(&socks));
        let acked = socks.iter().all(|s| sent[&s.label].iter().all(|(id, _)| s.acks.contains_key(id)));
        assert_always!(acked, "an emit sent before one that was relayed is answered", &all(&socks));
        let dropped: HashSet<&String> = socks.iter().flat_map(|s| sent[&s.label].iter().filter(|(id, _)| s.acks.get(id) == Some(&true)).map(|(_, t)| t)).collect();
        assert_always!(
            socks.iter().all(|s| tokens.iter().all(|t| dropped.contains(t) || s.msgs.iter().any(|(_, x)| x == t))),
            "a room message acknowledged as relayed reaches every peer of the room",
            &all(&socks)
        );
        let order = |s: &room::Sock| s.msgs.iter().map(|(_, t)| t.clone()).collect::<Vec<_>>();
        assert_always!(socks.iter().all(|s| order(s) == order(&socks[0])), "every peer of a room gets its messages in the same order", &all(&socks));
        // Presence is not ordered against messages: give it a moment.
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

        // One tab closes: the others are told.
        let gone = socks.pop().expect("a socket");
        let label = gone.label.clone();
        gone.close();
        let deadline = Instant::now() + Duration::from_secs(4 * patience);
        let told = |socks: &[room::Sock]| socks.iter().all(|s| !s.peers.contains_key(&label));
        while !told(&socks) && Instant::now() < deadline && socks.iter().all(|s| s.closed.is_none()) {
            for s in socks.iter_mut() {
                s.pump(Instant::now() + Duration::from_millis(60), |_| false);
            }
        }
        let open = socks.iter().all(|s| s.closed.is_none());
        assert_always!(told(&socks) || !after_faults || !open, "once faults stop, a peer that closed its socket leaves the room for every peer", &all(&socks));
        assert_sometimes!(told(&socks), "a peer that closed its socket leaves the room for every peer", &json!({ "artifact": art }));
        assert_always!(
            socks.iter().all(|s| s.left.iter().all(|l| labels.contains(l))),
            "a room reports as left only peers that were in it",
            &all(&socks)
        );
        socks.into_iter().for_each(room::Sock::close);
    }
}

// ----------------------------------------------------------------- the rules

fn pick(tc: &TestCase, n: usize) -> usize {
    tc.draw(gs::integers::<usize>().min_value(0).max_value(n.max(1) - 1))
}

#[hegel::concurrent_state_machine]
impl World {
    /// Publishes a new version, usually pinned to the newest version the
    /// model knows, sometimes to a stale one.
    #[rule(groups = ["main"], weight = 8)]
    fn publish(&self, tc: TestCase) {
        let (pod, inst, which, agent) = (pick(&tc, self.pods.len()), pick(&tc, self.insts.len()), pick(&tc, 64), pick(&tc, AGENTS_PER_INSTANCE));
        let stale = tc.draw(gs::weighted_booleans(0.15));
        let back = pick(&tc, 3) as u32;
        self.due();
        let _g = self.gate.read().unwrap_or_else(|e| e.into_inner());
        let token = token_of(self.next());
        let key = format!("k-{token}");
        let (id, if_version) = {
            let mut m = lock(&self.model);
            let live = m.live(inst);
            if live.is_empty() {
                return;
            }
            let art = live[which % live.len()];
            let a = &m.arts[art];
            if a.known >= MAX_VERSIONS {
                return;
            }
            let if_version = if stale { a.known.saturating_sub(back + 1).max(1) } else { a.known };
            let id = a.id.clone();
            m.publishes.insert(token.clone(), Publish { art, if_version, key: key.clone(), agent, acked: None, outcome: Applied::Unknown, replay_conflict: false });
            (id, if_version)
        };
        let body = json!({ "title": "workload", "if_version": if_version, "files": page(&token), "note": token });
        let auth = Auth::Agent(agent);
        let r = self.call(pod, inst, auth, "POST", &format!("/api/artifacts/{id}/versions"), Body::Json(body), Some(&key), PUBLISH_TIMEOUT);
        self.mind_session(pod, inst, auth, &r);
        self.record_publish(&token, &r, false);
    }

    /// Sends a publish whose outcome is unknown again, with its idempotency
    /// key, as an agent's retry does.
    #[rule(groups = ["main"], weight = 3)]
    fn replay_publish(&self, tc: TestCase) {
        let (pod, inst, which) = (pick(&tc, self.pods.len()), pick(&tc, self.insts.len()), pick(&tc, 64));
        self.due();
        let _g = self.gate.read().unwrap_or_else(|e| e.into_inner());
        let (id, token, key, if_version, agent) = {
            let m = lock(&self.model);
            let pending: Vec<(usize, &String)> = m.live(inst).into_iter().flat_map(|i| m.arts[i].pending.iter().map(move |t| (i, t))).collect();
            if pending.is_empty() {
                return;
            }
            let (art, token) = pending[which % pending.len()];
            let p = &m.publishes[token];
            (m.arts[art].id.clone(), token.clone(), p.key.clone(), p.if_version, p.agent)
        };
        let body = json!({ "title": "workload", "if_version": if_version, "files": page(&token), "note": token });
        let auth = Auth::Agent(agent);
        let r = self.call(pod, inst, auth, "POST", &format!("/api/artifacts/{id}/versions"), Body::Json(body), Some(&key), PUBLISH_TIMEOUT);
        self.mind_session(pod, inst, auth, &r);
        self.record_publish(&token, &r, true);
    }

    /// Creates an artifact, while the instance has fewer than the workload
    /// keeps.
    #[rule(groups = ["main"], weight = 1)]
    fn create_artifact(&self, tc: TestCase) {
        let (pod, inst, agent) = (pick(&tc, self.pods.len()), pick(&tc, self.insts.len()), pick(&tc, AGENTS_PER_INSTANCE));
        self.due();
        let _g = self.gate.read().unwrap_or_else(|e| e.into_inner());
        if lock(&self.model).live(inst).len() >= ARTIFACTS_PER_INSTANCE {
            return;
        }
        let auth = Auth::Agent(agent);
        let made = self.create(pod, inst, auth);
        if let Err(r) = &made {
            self.mind_session(pod, inst, auth, r);
        }
    }

    /// Reads one version's page, and checks whose content it holds.
    #[rule(groups = ["main"], weight = 6)]
    fn read_version(&self, tc: TestCase) {
        let (pod, inst, which, pickn) = (pick(&tc, self.pods.len()), pick(&tc, self.insts.len()), pick(&tc, 64), pick(&tc, 1024));
        let newest = tc.draw(gs::weighted_booleans(0.5));
        let owner = tc.draw(gs::booleans());
        self.due();
        let _g = self.gate.read().unwrap_or_else(|e| e.into_inner());
        let (art, id, n, acked, deleted) = {
            let m = lock(&self.model);
            let all: Vec<usize> = (0..m.arts.len()).filter(|&i| m.arts[i].inst == inst).collect();
            if all.is_empty() {
                return;
            }
            let art = all[which % all.len()];
            let a = &m.arts[art];
            // One past the newest known version too: an unknown publish may
            // have made it.
            let top = a.known + 1;
            let n = if newest { top - (pickn as u32 % 2) } else { 1 + pickn as u32 % top };
            (art, a.id.clone(), n, a.acked.get(&n).cloned(), a.deleted)
        };
        let auth = if owner { Auth::Owner } else { Auth::Agent(0) };
        let r = self.call(pod, inst, auth, "GET", &format!("/api/artifacts/{id}/versions/{n}/files/index.html"), Body::None, None, TIMEOUT);
        self.mind_session(pod, inst, auth, &r);
        let Ok(r) = r else { return };
        let d = json!({ "artifact": id, "version": n, "status": r.status, "response": r.text.chars().take(300).collect::<String>() });
        if r.ok() {
            assert_always!(deleted != Deleted::Acked, "a deleted artifact's versions are not served", &d);
            self.check_content(art, n, &r.text, acked.as_deref(), "read_version");
            let mut m = lock(&self.model);
            let a = &mut m.arts[art];
            a.known = a.known.max(n);
        } else if r.status == 404 {
            let still = lock(&self.model).arts[art].deleted;
            assert_always!(
                acked.is_none() || deleted != Deleted::No || still != Deleted::No,
                "an acknowledged version is served",
                &d
            );
        }
    }

    /// Reads the artifact, whose current version never goes back.
    #[rule(groups = ["main"], weight = 3)]
    fn get_artifact(&self, tc: TestCase) {
        let (pod, inst, which, agent) = (pick(&tc, self.pods.len()), pick(&tc, self.insts.len()), pick(&tc, 64), pick(&tc, AGENTS_PER_INSTANCE));
        self.due();
        let _g = self.gate.read().unwrap_or_else(|e| e.into_inner());
        let (art, id, max_acked, deleted) = {
            let m = lock(&self.model);
            let all: Vec<usize> = (0..m.arts.len()).filter(|&i| m.arts[i].inst == inst).collect();
            if all.is_empty() {
                return;
            }
            let art = all[which % all.len()];
            let a = &m.arts[art];
            (art, a.id.clone(), a.max_acked, a.deleted)
        };
        let auth = Auth::Agent(agent);
        let r = self.call(pod, inst, auth, "GET", &format!("/api/artifacts/{id}"), Body::None, None, TIMEOUT);
        self.mind_session(pod, inst, auth, &r);
        let Ok(r) = r else { return };
        let d = json!({ "artifact": id, "max_acked": max_acked, "status": r.status, "response": r.text.chars().take(300).collect::<String>() });
        if r.ok() {
            assert_always!(deleted != Deleted::Acked, "a deleted artifact is not served", &d);
            let current = r.json["artifact"]["current_version"].as_u64().unwrap_or(0) as u32;
            assert_always!(
                current >= max_acked,
                "an artifact's current version is at or past its newest acknowledged version",
                &d
            );
            let mut m = lock(&self.model);
            let a = &mut m.arts[art];
            a.known = a.known.max(current);
        } else if r.status == 404 {
            let still = lock(&self.model).arts[art].deleted;
            assert_always!(deleted != Deleted::No || still != Deleted::No, "an artifact that was not deleted is served", &d);
        }
    }

    /// Lists the versions: every acknowledged one, numbered without a gap.
    #[rule(groups = ["main"], weight = 2)]
    fn list_versions(&self, tc: TestCase) {
        let (pod, inst, which, agent) = (pick(&tc, self.pods.len()), pick(&tc, self.insts.len()), pick(&tc, 64), pick(&tc, AGENTS_PER_INSTANCE));
        self.due();
        let _g = self.gate.read().unwrap_or_else(|e| e.into_inner());
        let (id, acked) = {
            let m = lock(&self.model);
            let live = m.live(inst);
            if live.is_empty() {
                return;
            }
            let a = &m.arts[live[which % live.len()]];
            (a.id.clone(), a.acked.keys().copied().collect::<Vec<u32>>())
        };
        let auth = Auth::Agent(agent);
        let r = self.call(pod, inst, auth, "GET", &format!("/api/artifacts/{id}/versions"), Body::None, None, TIMEOUT);
        self.mind_session(pod, inst, auth, &r);
        let Ok(r) = r else { return };
        if !r.ok() {
            return;
        }
        let mut listed: Vec<u32> = r.json["versions"].as_array().map(|v| v.iter().filter_map(|x| x["n"].as_u64()).map(|n| n as u32).collect()).unwrap_or_default();
        listed.sort_unstable();
        let d = json!({ "artifact": id, "listed": listed, "acked": acked });
        assert_always!(
            acked.iter().all(|n| listed.binary_search(n).is_ok()),
            "the version list holds every acknowledged version",
            &d
        );
        assert_always!(
            listed.iter().enumerate().all(|(i, n)| *n == i as u32 + 1),
            "an artifact's versions are numbered from one without a gap",
            &d
        );
    }

    /// Writes a document, pinned to the version the model knows; sometimes
    /// to a stale one, or with no pin at all.
    #[rule(groups = ["main"], weight = 6)]
    fn write_doc(&self, tc: TestCase) {
        let (pod, inst, which, slot, agent) = (pick(&tc, self.pods.len()), pick(&tc, self.insts.len()), pick(&tc, 64), pick(&tc, DOCS_PER_ARTIFACT), pick(&tc, AGENTS_PER_INSTANCE));
        let stale = tc.draw(gs::weighted_booleans(0.15));
        let unpinned = tc.draw(gs::weighted_booleans(0.05));
        self.due();
        let _g = self.gate.read().unwrap_or_else(|e| e.into_inner());
        let token = token_of(self.next());
        let (art, id, pin) = {
            let mut m = lock(&self.model);
            let live = m.live(inst);
            if live.is_empty() {
                return;
            }
            let art = live[which % live.len()];
            let a = &mut m.arts[art];
            let doc = &mut a.docs[slot];
            let pin = if unpinned || doc.known == 0 { None } else if stale { Some(doc.known.saturating_sub(1).max(1)) } else { Some(doc.known) };
            doc.writes.insert(token.clone(), None);
            (art, a.id.clone(), pin)
        };
        let mut body = json!({ "data": { "token": token } });
        if let Some(p) = pin {
            body["if_version"] = json!(p);
        }
        let auth = Auth::Agent(agent);
        let r = self.call(pod, inst, auth, "PUT", &format!("/api/artifacts/{id}/docs/notes/d{slot}"), Body::Json(body), None, TIMEOUT);
        self.mind_session(pod, inst, auth, &r);
        let Ok(r) = r else { return };
        let mut m = lock(&self.model);
        let doc = &mut m.arts[art].docs[slot];
        let d = json!({ "artifact": id, "doc": slot, "token": token, "if_version": pin, "status": r.status,
                        "response": r.text.chars().take(300).collect::<String>() });
        if r.ok() {
            let v = r.json["doc"]["version"].as_u64().unwrap_or(0);
            assert_always!(pin.is_none_or(|p| v > p), "a document write is acknowledged with a version past its pin", &d);
            let other = doc.acked.get(&v).filter(|t| t.as_str() != token).cloned();
            assert_always!(other.is_none(), "a document version is acknowledged to one write only", &json!({ "artifact": id, "doc": slot, "version": v, "token": token, "other": other }));
            if let Some(p) = pin {
                assert_always!(doc.pins.insert(p), "no two writes pinned to one version of a document both succeed", &d);
            }
            doc.writes.insert(token.clone(), Some(v));
            doc.acked.insert(v, token);
            doc.max_acked = doc.max_acked.max(v);
            doc.known = doc.known.max(v);
            // Old versions are no longer read: keep the newest few.
            while doc.acked.len() > 64 {
                let (old, t) = doc.acked.pop_first().expect("a version");
                doc.pins.remove(&old);
                doc.writes.remove(&t);
            }
        } else if r.code() == "conflict" {
            let current = r.json["error"]["current"].as_u64();
            assert_always!(current != pin || pin.is_none(), "a document conflict names a current version other than the pinned one", &d);
            assert_sometimes!(true, "a document write pinned to a stale version is refused", &d);
            if let Some(c) = current {
                doc.known = doc.known.max(c);
            }
        } else if r.code() == "if_version_required" {
            assert_sometimes!(true, "a document write without a pin is refused when the document exists", &d);
            if let Some(c) = r.json["error"]["current"].as_u64() {
                doc.known = doc.known.max(c);
            }
        }
    }

    /// Reads a document: its version never goes back, and holds the write
    /// that was acknowledged with it.
    #[rule(groups = ["main"], weight = 4)]
    fn read_doc(&self, tc: TestCase) {
        let (pod, inst, which, slot, agent) = (pick(&tc, self.pods.len()), pick(&tc, self.insts.len()), pick(&tc, 64), pick(&tc, DOCS_PER_ARTIFACT), pick(&tc, AGENTS_PER_INSTANCE));
        self.due();
        let _g = self.gate.read().unwrap_or_else(|e| e.into_inner());
        let (art, id, max_acked) = {
            let m = lock(&self.model);
            let live = m.live(inst);
            if live.is_empty() {
                return;
            }
            let art = live[which % live.len()];
            (art, m.arts[art].id.clone(), m.arts[art].docs[slot].max_acked)
        };
        let auth = Auth::Agent(agent);
        let r = self.call(pod, inst, auth, "GET", &format!("/api/artifacts/{id}/docs/notes/d{slot}"), Body::None, None, TIMEOUT);
        self.mind_session(pod, inst, auth, &r);
        let Ok(r) = r else { return };
        let mut m = lock(&self.model);
        let deleted = m.arts[art].deleted;
        let doc = &mut m.arts[art].docs[slot];
        let d = json!({ "artifact": id, "doc": slot, "max_acked": max_acked, "status": r.status,
                        "response": r.text.chars().take(300).collect::<String>() });
        if r.ok() {
            let v = r.json["doc"]["version"].as_u64().unwrap_or(0);
            let found = r.json["doc"]["data"]["token"].as_str().map(String::from);
            assert_always!(v >= max_acked, "a document's version is at or past its newest acknowledged write", &d);
            assert_always!(
                found.as_ref().is_some_and(|t| doc.writes.contains_key(t)) || v < doc.acked.keys().next().copied().unwrap_or(0),
                "a document holds a value the workload wrote to it",
                &d
            );
            assert_always!(
                doc.acked.get(&v).is_none_or(|t| found.as_deref() == Some(t.as_str())),
                "a document version holds the write acknowledged with it",
                &d
            );
            doc.known = doc.known.max(v);
        } else if r.status == 404 && deleted == Deleted::No {
            assert_always!(max_acked == 0, "a document with an acknowledged write is served", &d);
        }
    }

    /// Opens a comment thread on an artifact, as its owner in a browser.
    #[rule(groups = ["main"], weight = 1)]
    fn open_thread(&self, tc: TestCase) {
        let (pod, inst, which) = (pick(&tc, self.pods.len()), pick(&tc, self.insts.len()), pick(&tc, 64));
        self.due();
        let _g = self.gate.read().unwrap_or_else(|e| e.into_inner());
        let token = token_of(self.next());
        let (art, id, version) = {
            let m = lock(&self.model);
            let live = m.live(inst);
            if live.is_empty() {
                return;
            }
            let art = live[which % live.len()];
            let a = &m.arts[art];
            if a.threads.len() >= MAX_THREADS {
                return;
            }
            (art, a.id.clone(), a.max_acked.max(1))
        };
        let form = vec![("anchor", json!({ "kind": "artifact" }).to_string()), ("body", token.clone()), ("version", version.to_string())];
        let r = self.call(pod, inst, Auth::Owner, "POST", &format!("/api/artifacts/{id}/threads"), Body::Form(form), None, TIMEOUT);
        if let Ok(r) = r
            && r.ok()
            && let Some(tid) = r.json["thread"]["id"].as_str()
        {
            lock(&self.model).arts[art].threads.push(Thread { id: tid.to_string(), comments: vec![token] });
        }
    }

    /// Adds a comment to a thread.
    #[rule(groups = ["main"], weight = 3)]
    fn comment(&self, tc: TestCase) {
        let (pod, inst, which, th) = (pick(&tc, self.pods.len()), pick(&tc, self.insts.len()), pick(&tc, 64), pick(&tc, 64));
        self.due();
        let _g = self.gate.read().unwrap_or_else(|e| e.into_inner());
        let token = token_of(self.next());
        let (art, id, t, tid) = {
            let m = lock(&self.model);
            let live: Vec<usize> = m.live(inst).into_iter().filter(|&i| !m.arts[i].threads.is_empty()).collect();
            if live.is_empty() {
                return;
            }
            let art = live[which % live.len()];
            let a = &m.arts[art];
            let t = th % a.threads.len();
            if a.threads[t].comments.len() >= MAX_COMMENTS {
                return;
            }
            (art, a.id.clone(), t, a.threads[t].id.clone())
        };
        let r = self.call(pod, inst, Auth::Owner, "POST", &format!("/api/artifacts/{id}/threads/{tid}/comments"), Body::Json(json!({ "body": token })), None, TIMEOUT);
        if r.is_ok_and(|r| r.ok()) {
            lock(&self.model).arts[art].threads[t].comments.push(token);
        }
    }

    /// Lists an artifact's threads: every acknowledged thread and comment.
    #[rule(groups = ["main"], weight = 2)]
    fn list_threads(&self, tc: TestCase) {
        let (pod, inst, which) = (pick(&tc, self.pods.len()), pick(&tc, self.insts.len()), pick(&tc, 64));
        let owner = tc.draw(gs::booleans());
        self.due();
        let _g = self.gate.read().unwrap_or_else(|e| e.into_inner());
        let (id, want) = {
            let m = lock(&self.model);
            let live: Vec<usize> = m.live(inst).into_iter().filter(|&i| !m.arts[i].threads.is_empty()).collect();
            if live.is_empty() {
                return;
            }
            let a = &m.arts[live[which % live.len()]];
            (a.id.clone(), a.threads.iter().map(|t| (t.id.clone(), t.comments.clone())).collect::<Vec<_>>())
        };
        let auth = if owner { Auth::Owner } else { Auth::Agent(0) };
        let r = self.call(pod, inst, auth, "GET", &format!("/api/artifacts/{id}/threads?include_resolved=true&limit=200"), Body::None, None, TIMEOUT);
        self.mind_session(pod, inst, auth, &r);
        let Ok(r) = r else { return };
        if !r.ok() {
            return;
        }
        let empty = Vec::new();
        let listed = r.json["threads"].as_array().unwrap_or(&empty);
        for (tid, comments) in want {
            let thread = listed.iter().find(|t| t["id"].as_str() == Some(&tid));
            let text = thread.map(|t| t.to_string()).unwrap_or_default();
            let missing: Vec<&String> = comments.iter().filter(|c| !text.contains(c.as_str())).collect();
            assert_always!(
                thread.is_some() && missing.is_empty(),
                "the thread list holds every acknowledged thread and comment",
                &json!({ "artifact": id, "thread": tid, "listed": thread.is_some(), "missing": missing })
            );
        }
    }

    /// Deletes an artifact that has gathered some versions, rarely.
    #[rule(groups = ["main"], weight = 1)]
    fn delete_artifact(&self, tc: TestCase) {
        let (pod, inst, which, agent) = (pick(&tc, self.pods.len()), pick(&tc, self.insts.len()), pick(&tc, 64), pick(&tc, AGENTS_PER_INSTANCE));
        let go = tc.draw(gs::weighted_booleans(0.05));
        self.due();
        let _g = self.gate.read().unwrap_or_else(|e| e.into_inner());
        if !go {
            return;
        }
        let (art, id) = {
            let mut m = lock(&self.model);
            let old: Vec<usize> = m.live(inst).into_iter().filter(|&i| m.arts[i].max_acked >= 6).collect();
            if old.is_empty() {
                return;
            }
            let art = old[which % old.len()];
            m.arts[art].deleted = Deleted::Sent;
            (art, m.arts[art].id.clone())
        };
        let auth = Auth::Agent(agent);
        let r = self.call(pod, inst, auth, "DELETE", &format!("/api/artifacts/{id}"), Body::None, None, TIMEOUT);
        self.mind_session(pod, inst, auth, &r);
        match applied(&r) {
            Applied::Yes => {
                assert_reachable!("an artifact is deleted", &json!({ "artifact": id }));
                lock(&self.model).arts[art].deleted = Deleted::Acked;
            }
            Applied::No => lock(&self.model).arts[art].deleted = Deleted::No,
            Applied::Unknown => {}
        }
    }

    /// Asks an instance's health through a pod, and notes its restarts.
    #[rule(groups = ["main"], weight = 2)]
    fn health(&self, tc: TestCase) {
        let (pod, inst) = (pick(&tc, self.pods.len()), pick(&tc, self.insts.len()));
        self.due();
        let _g = self.gate.read().unwrap_or_else(|e| e.into_inner());
        let Ok(r) = self.call(pod, inst, Auth::None, "GET", "/healthz", Body::None, None, TIMEOUT) else { return };
        if let Some(s) = r.json["started_at"].as_str().filter(|_| r.ok()) {
            let was = lock(&self.model).started.insert(inst, s.to_string());
            assert_sometimes!(
                was.as_deref().is_some_and(|w| w != s),
                "an instance answers again after its process restarted",
                &json!({ "instance": self.insts[inst].name, "was": was, "now": s })
            );
        }
        // Whichever pod answers, and whatever the fleet is going through,
        // a host is answered by the instance whose origin it is.
        let Ok(r) = self.call(pod, inst, Auth::None, "GET", "/api/hosted/me", Body::None, None, TIMEOUT) else { return };
        if r.ok() {
            assert_always!(
                r.json["origin"].as_str() == Some(self.insts[inst].origin.as_str()),
                "a host is answered by the instance whose origin it is",
                &json!({ "host": self.insts[inst].host, "pod": pod, "response": r.text.chars().take(300).collect::<String>() })
            );
        }
    }

    /// A round of a room: two to four tabs of the owner's browser, through
    /// either pod, each setting presence and sending messages at once.
    #[rule(groups = ["main"], weight = 5)]
    fn room(&self, tc: TestCase) {
        let (inst, which) = (pick(&tc, self.insts.len()), pick(&tc, 64));
        let n = 2 + pick(&tc, 3);
        let socks = (0..n).map(|_| (pick(&tc, self.pods.len()), tc.draw(gs::weighted_booleans(0.7)))).collect();
        let plan = RoomPlan { socks, msgs_each: 1 + pick(&tc, 5), presences_each: pick(&tc, 4) };
        self.due();
        let _g = self.gate.read().unwrap_or_else(|e| e.into_inner());
        let art = {
            let m = lock(&self.model);
            let live = m.live(inst);
            if live.is_empty() { return }
            m.arts[live[which % live.len()]].id.clone()
        };
        self.room_round(inst, &art, &plan, false);
    }

    /// Requests no tenant should have answered: an unknown host, another
    /// tenant's artifact, a browser write from another origin, a publish
    /// with no credential.
    #[rule(groups = ["main"], weight = 2)]
    fn isolation(&self, tc: TestCase) {
        let (pod, inst, which, kind) = (pick(&tc, self.pods.len()), pick(&tc, self.insts.len()), pick(&tc, 64), pick(&tc, 4));
        self.due();
        let _g = self.gate.read().unwrap_or_else(|e| e.into_inner());
        let i = &self.insts[inst];
        let other = (inst + 1) % self.insts.len();
        let theirs = {
            let m = lock(&self.model);
            let live = m.live(other);
            live.get(which % live.len().max(1)).map(|&a| m.arts[a].id.clone())
        };
        match kind {
            0 => {
                let r = self.send(pod, "nobody.test", "https://nobody.test", None, Auth::None, "GET", "/healthz", Body::None, None, TIMEOUT);
                if let Ok(r) = r {
                    assert_always!(r.status == 404, "a host no instance names is answered 404", &json!({ "status": r.status, "response": r.text.chars().take(200).collect::<String>() }));
                }
            }
            1 => {
                let Some(id) = theirs else { return };
                // This tenant's credentials and host, the other tenant's
                // artifact.
                for auth in [Auth::Owner, Auth::Agent(0)] {
                    let r = self.call(pod, inst, auth, "GET", &format!("/api/artifacts/{id}"), Body::None, None, TIMEOUT);
                    if let Ok(r) = r {
                        assert_always!(!r.ok(), "an instance does not serve another tenant's artifact", &json!({ "host": i.host, "artifact": id, "status": r.status }));
                    }
                }
            }
            2 => {
                let r = self.send(pod, &i.host, "https://elsewhere.test", Some(i), Auth::Owner, "POST", "/api/hosted/agent-tokens", Body::Json(json!({ "label": "x" })), None, TIMEOUT);
                if let Ok(r) = r {
                    assert_always!(!r.ok(), "a browser write from another origin is refused", &json!({ "status": r.status, "response": r.text.chars().take(200).collect::<String>() }));
                }
            }
            _ => {
                let token = token_of(self.next());
                let r = self.call(pod, inst, Auth::None, "POST", "/api/artifacts", Body::Json(json!({ "contract": "clax@1.0", "title": "x", "files": page(&token) })), None, TIMEOUT);
                if let Ok(r) = r {
                    assert_always!(!r.ok(), "a publish with no credential is refused", &json!({ "status": r.status, "response": r.text.chars().take(200).collect::<String>() }));
                }
            }
        }
    }

    /// Rarely: stops faults, checks what must hold once they stop, and ends
    /// the timeline.
    #[rule(groups = ["main"])]
    fn eventually_rule(&self, tc: TestCase) {
        let go = tc.draw(gs::weighted_booleans(0.001));
        if go && self.eventually_on && self.began.elapsed() > Duration::from_secs(5) {
            self.eventually();
        }
    }
}

impl World {
    /// Publishes a new artifact and adds it to the model.
    fn create(&self, pod: usize, inst: usize, auth: Auth) -> Result<usize, Result<Resp, String>> {
        let token = token_of(self.next());
        let key = format!("k-{token}");
        let body = json!({ "contract": "clax@1.0", "title": "workload", "files": page(&token), "capabilities": { "db": {}, "room": { "topics": { "play": "interact", "sync": "interact" } } } });
        let r = self.call(pod, inst, auth, "POST", "/api/artifacts", Body::Json(body), Some(&key), PUBLISH_TIMEOUT);
        let made = r.as_ref().ok().filter(|r| r.ok()).and_then(|r| Some((r.json["artifact"]["id"].as_str()?.to_string(), r.json["version"]["n"].as_u64()? as u32)));
        let Some((id, n)) = made else { return Err(r) };
        let mut m = lock(&self.model);
        let art = m.arts.len();
        m.publishes.insert(token.clone(), Publish { art, if_version: 0, key, agent: 0, acked: Some(n), outcome: Applied::Yes, replay_conflict: false });
        m.arts.push(Art {
            inst,
            id,
            acked: BTreeMap::from([(n, token)]),
            max_acked: n,
            known: n,
            pending: Vec::new(),
            deleted: Deleted::No,
            docs: (0..DOCS_PER_ARTIFACT).map(|_| Doc::default()).collect(),
            threads: Vec::new(),
        });
        Ok(art)
    }
}

// ------------------------------------------------------------------- startup

/// Repeats `step` until it answers, printing what it waits for when that
/// changes. No deadline of its own: the setup timeout bounds it.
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

fn env_list(name: &str) -> Vec<String> {
    std::env::var(name)
        .unwrap_or_else(|_| panic!("{name} is not set"))
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

fn describe(r: &Result<Resp, String>) -> String {
    match r {
        Ok(r) => format!("{} {}", r.status, r.text.chars().take(200).collect::<String>()),
        Err(e) => e.clone(),
    }
}

fn start() -> World {
    let pods = env_list("CLAX_PODS");
    let admin = env_list("CLAX_ADMIN");
    // name|origin|setup secret|shard
    let insts: Vec<Instance> = env_list("CLAX_INSTANCES")
        .iter()
        .map(|s| {
            let f: Vec<&str> = s.split('|').collect();
            Instance {
                name: f[0].into(),
                origin: f[1].into(),
                host: f[1].split("://").nth(1).expect("an origin").into(),
                secret: f[2].into(),
                shard: f[3].parse().expect("a shard"),
                cookie: String::new(),
                agents: Vec::new(),
            }
        })
        .collect();
    let http = reqwest::blocking::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(2))
        .pool_idle_timeout(Duration::from_secs(5))
        .build()
        .expect("an HTTP client");
    let mut w = World {
        pods,
        admin,
        insts,
        http,
        model: Mutex::new(Model::default()),
        counter: AtomicU64::new(1),
        gate: RwLock::new(()),
        stopping: AtomicBool::new(false),
        eventually_on: std::env::var("DRIVER_EVENTUALLY").as_deref() != Ok("off"),
        eventually_after: std::env::var("DRIVER_EVENTUALLY_AFTER_SECS").ok().and_then(|s| s.parse().ok()).map(Duration::from_secs),
        began: Instant::now(),
    };

    for p in 0..w.pods.len() {
        until(&format!("pod {p} to be ready"), || {
            if w.pod_ready(p) { Ok(()) } else { Err(format!("{}/readyz does not answer 200", w.admin[p])) }
        });
    }
    // Each instance's owner: the first visit to /setup, with its secret.
    for i in 0..w.insts.len() {
        let pod = w.insts[i].shard;
        until(&format!("instance {} to answer", w.insts[i].name), || {
            let r = w.call(pod, i, Auth::None, "GET", "/api/hosted/me", Body::None, None, Duration::from_secs(30));
            if r.as_ref().is_ok_and(|r| r.ok()) { Ok(()) } else { Err(describe(&r)) }
        });
        let cookie = until(&format!("instance {} to be set up", w.insts[i].name), || {
            let inst = &w.insts[i];
            let r = w
                .http
                .post(format!("{}/api/hosted/setup", w.pods[pod]))
                .timeout(Duration::from_secs(30))
                .header("Host", &inst.host)
                .header("Origin", &inst.origin)
                .json(&json!({ "secret": inst.secret, "name": "Workload Owner" }))
                .send()
                .map_err(|e| e.to_string())?;
            let status = r.status();
            let cookie = r
                .headers()
                .get_all("set-cookie")
                .iter()
                .filter_map(|v| v.to_str().ok())
                .find(|v| v.contains("clax_session="))
                .and_then(|v| v.split(';').next())
                .map(String::from);
            match cookie {
                Some(c) if status.is_success() => Ok(c),
                _ => Err(format!("{status} {}", r.text().unwrap_or_default().chars().take(200).collect::<String>())),
            }
        });
        w.insts[i].cookie = cookie;
        for a in 0..AGENTS_PER_INSTANCE {
            let token = until(&format!("instance {} agent token {a}", w.insts[i].name), || {
                let r = w.call(pod, i, Auth::Owner, "POST", "/api/hosted/agent-tokens", Body::Json(json!({ "label": format!("driver-{a}") })), None, Duration::from_secs(30));
                r.as_ref().ok().filter(|r| r.ok()).and_then(|r| r.json["token"].as_str().map(String::from)).ok_or_else(|| describe(&r))
            });
            w.insts[i].agents.push(Agent { token, session: Mutex::new(Default::default()) });
            until(&format!("instance {} agent {a}'s session", w.insts[i].name), || {
                if w.renew_session(pod, i, a) { Ok(()) } else { Err("POST /api/sessions did not answer a session".into()) }
            });
        }
    }
    // The system serves the workload: a publish through each pod, read back
    // through the other.
    for i in 0..w.insts.len() {
        for p in 0..w.pods.len() {
            let art = until(&format!("instance {} to take a publish through pod {p}", w.insts[i].name), || {
                w.create(p, i, Auth::Agent(0)).map_err(|r| describe(&r))
            });
            let id = lock(&w.model).arts[art].id.clone();
            let other = (p + 1) % w.pods.len();
            until(&format!("pod {other} to serve artifact {id}"), || {
                let r = w.call(other, i, Auth::Owner, "GET", &format!("/api/artifacts/{id}/versions/1/files/index.html"), Body::None, None, Duration::from_secs(30));
                if r.as_ref().is_ok_and(|r| r.ok() && find_token(&r.text).is_some()) { Ok(()) } else { Err(describe(&r)) }
            });
        }
    }
    w
}

#[hegel::main(phases = [hegel::Phase::Generate])]
fn main(tc: TestCase) {
    antithesis_sdk::antithesis_init();
    let mut w = start();
    antithesis_sdk::lifecycle::setup_complete(&json!({ "pods": w.pods, "instances": w.insts.iter().map(|i| i.name.clone()).collect::<Vec<_>>() }));
    println!("setup: complete; waiting for /workload-active");
    while !std::path::Path::new("/workload-active").exists() {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_reachable!("the workload starts", &json!({}));
    println!("the workload starts");
    w.began = Instant::now();
    hegel::stateful::machine(w).steps(i64::MAX).min_concurrency(2).max_concurrency(6).run_concurrent(tc);
}
