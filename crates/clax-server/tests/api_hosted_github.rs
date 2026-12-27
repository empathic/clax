//! GitHub sign-in on a hosted daemon (`clax_server::connections`), against a
//! fake GitHub: the owner's login signs in as the owner, anyone else as a
//! person of their own, made at their first sign-in, whose rights reach
//! only what they made; a blocked account and a forged state are refused;
//! sign-ups are rate limited and members' artifacts capped.

use crate::common::hop_target;
use axum::extract::{Form, State};
use axum::http::HeaderMap;
use axum::routing::{get, post};
use clax_core::working::ManualClock;
use clax_store::identities::OwnerDesignation;
use clax_testkit::TestServer;
use reqwest::header::{COOKIE, HOST, LOCATION, ORIGIN, SET_COOKIE};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

const SECRET: &str = "the setup secret";

/// The fake GitHub's accounts by code (`code-<id>`), and the verifier each
/// token exchange sent.
#[derive(Clone, Default)]
struct Fake {
    users: Arc<Mutex<HashMap<i64, Value>>>,
    verifiers: Arc<Mutex<Vec<String>>>,
}

async fn access_token(
    State(f): State<Fake>,
    Form(form): Form<HashMap<String, String>>,
) -> axum::Json<Value> {
    assert_eq!(
        form.get("client_id").map(String::as_str),
        Some("the-client")
    );
    assert_eq!(
        form.get("client_secret").map(String::as_str),
        Some("the-client-secret")
    );
    f.verifiers
        .lock()
        .unwrap()
        .push(form.get("code_verifier").cloned().unwrap_or_default());
    let code = form.get("code").cloned().unwrap_or_default();
    match code.strip_prefix("code-") {
        Some(id) => {
            axum::Json(json!({"access_token": format!("tok-{id}"), "token_type": "bearer"}))
        }
        None => axum::Json(json!({"error": "bad_verification_code"})),
    }
}

async fn user(State(f): State<Fake>, headers: HeaderMap) -> axum::response::Response {
    use axum::response::IntoResponse;
    let auth = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(headers.contains_key("user-agent"));
    let id: Option<i64> = auth
        .strip_prefix("Bearer tok-")
        .and_then(|i| i.parse().ok());
    match id.and_then(|i| f.users.lock().unwrap().get(&i).cloned()) {
        Some(u) => axum::Json(u).into_response(),
        None => axum::http::StatusCode::UNAUTHORIZED.into_response(),
    }
}

struct Site {
    ts: TestServer,
    clock: Arc<ManualClock>,
    fake: Fake,
    http: reqwest::Client,
    host: String,
}

impl Site {
    async fn new(max_artifacts: u64) -> Site {
        Site::build(max_artifacts, None, None).await
    }

    /// [`Site::new`] whose web build carries the quickstart release `mark`.
    async fn with_quickstart(mark: &str) -> Site {
        Site::build(2, Some(mark), None).await
    }

    /// This site restarted on the same home with release `mark`: its people
    /// and artifacts stay, and a later hour is its clock's.
    async fn restarted_with_quickstart(&self, mark: &str) -> Site {
        Site::build(2, Some(mark), Some(&self.ts)).await
    }

    async fn build(
        max_artifacts: u64,
        quickstart: Option<&str>,
        before: Option<&TestServer>,
    ) -> Site {
        let release = quickstart
            .and_then(|m| {
                clax_core::quickstart::Release::from_tree(&clax_testkit::quickstart_tree(m))
            })
            .map(Arc::new);
        let fake = Fake::default();
        let app = axum::Router::new()
            .route("/login/oauth/access_token", post(access_token))
            .route("/user", get(user))
            .with_state(fake.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let gh = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let at = if before.is_some() {
            "2026-10-14T14:00:00Z"
        } else {
            "2026-10-14T10:00:00Z"
        };
        let clock = Arc::new(ManualClock::at(at));
        let limits: Arc<dyn clax_core::working::Clock> = clock.clone();
        let setup = move |s: &mut clax_http::state::AppState| {
            s.quickstart = release;
            let origin = format!("http://localhost:{}", s.port);
            let github = clax_http::connections::github::GitHub::new(
                "the-client",
                "the-client-secret",
                Some(&gh),
                Some(&gh),
            )
            .unwrap();
            let h = clax_http::hosted::Hosted::new(&origin, Some(SECRET))
                .unwrap()
                .with_clock(limits)
                .with_connection(Arc::new(github))
                .with_owner(Some(OwnerDesignation::github("TheOwner")))
                .with_member_caps(max_artifacts);
            s.store.set_member_caps(Some(h.member_caps));
            s.hosted = Some(Arc::new(h));
        };
        let ts = match before {
            Some(b) => {
                b.reopened_hosted_with(clock.clone(), Some(SECRET), setup)
                    .await
            }
            None => TestServer::spawn_hosted_with(clock.clone(), Some(SECRET), setup).await,
        };
        let host = format!("localhost:{}", ts.addr.port());
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        Site {
            ts,
            clock,
            fake,
            http,
            host,
        }
    }

    fn account(&self, id: i64, login: &str, name: Option<&str>) {
        self.fake.users.lock().unwrap().insert(
            id,
            json!({"id": id, "login": login, "name": name, "avatar_url": format!("https://avatars.example/{id}")}),
        );
    }

    fn get(&self, path: &str, cookie: Option<&str>) -> reqwest::RequestBuilder {
        let mut r = self
            .http
            .get(format!("{}{path}", self.ts.base))
            .header(HOST, &self.host);
        if let Some(c) = cookie {
            r = r.header(COOKIE, c);
        }
        r
    }

    /// `/auth/github`'s redirect: the `state` it sends and the flow cookie.
    async fn start(&self) -> (String, String) {
        self.start_at("/auth/github").await
    }

    /// [`Site::start`] from `path` (`/auth/github` with its query).
    async fn start_at(&self, path: &str) -> (String, String) {
        let res = self.get(path, None).send().await.unwrap();
        assert_eq!(res.status(), 303);
        let to = url::Url::parse(res.headers()[LOCATION].to_str().unwrap()).unwrap();
        assert!(to.path().ends_with("/login/oauth/authorize"));
        let q: HashMap<_, _> = to.query_pairs().into_owned().collect();
        assert_eq!(q["client_id"], "the-client");
        assert_eq!(q["scope"], "read:user");
        assert_eq!(q["code_challenge_method"], "S256");
        assert_eq!(
            q["redirect_uri"],
            format!("http://{}/auth/github/callback", self.host)
        );
        let cookie = cookie_of(&res, "clax_flow_github").expect("a flow cookie");
        (q["state"].clone(), format!("clax_flow_github={cookie}"))
    }

    /// Signs a new browser in as GitHub account `id`: its session cookie,
    /// or the refusal's status.
    async fn sign_in(&self, id: i64) -> Result<String, u16> {
        // Attempts come back with time: each sign-in is a minute apart.
        self.clock.advance(60);
        let (state, flow) = self.start().await;
        let res = self
            .get(
                &format!("/auth/github/callback?code=code-{id}&state={state}"),
                Some(&flow),
            )
            .send()
            .await
            .unwrap();
        if res.status() != 200 {
            return Err(res.status().as_u16());
        }
        let session = cookie_of(&res, "clax_session").expect("a session");
        assert_eq!(hop_target(res).await, "/");
        Ok(format!("clax_session={session}"))
    }

    /// Signs a new browser in as GitHub account `id` from
    /// `/auth/github?next=<next>`: its session cookie and where the
    /// callback sends it.
    async fn sign_in_next(&self, id: i64, next: &str) -> (String, String) {
        self.clock.advance(60);
        let q = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("next", next)
            .finish();
        let (state, flow) = self.start_at(&format!("/auth/github?{q}")).await;
        let res = self
            .get(
                &format!("/auth/github/callback?code=code-{id}&state={state}"),
                Some(&flow),
            )
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 200, "{next:?}");
        let session = cookie_of(&res, "clax_session").expect("a session");
        let to = hop_target(res).await;
        (format!("clax_session={session}"), to)
    }

    async fn me(&self, session: &str) -> Value {
        self.get("/api/hosted/me", Some(session))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    async fn token(&self, session: &str) -> String {
        let v: Value = self
            .http
            .post(format!("{}/api/hosted/agent-tokens", self.ts.base))
            .header(HOST, &self.host)
            .header(ORIGIN, format!("http://{}", self.host))
            .header(COOKIE, session)
            .json(&json!({"label": "laptop"}))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        v["token"].as_str().unwrap().to_string()
    }

    /// Publishes a new artifact through the MCP adapter with agent token
    /// `token`: its ID, or the tool's error code.
    async fn publish(&self, token: &str, title: &str) -> Result<String, String> {
        let post = |body: Value, session: Option<&str>| {
            let mut r = self
                .http
                .post(format!("{}{}", self.ts.base, clax_testkit::mcp::ADAPTER))
                .header("accept", clax_testkit::mcp::ACCEPT)
                .header(HOST, &self.host)
                .bearer_auth(token)
                .json(&body);
            if let Some(s) = session {
                r = r.header("mcp-session-id", s);
            }
            r.send()
        };
        let res = post(clax_testkit::mcp::initialize(), None).await.unwrap();
        assert_eq!(res.status(), 200);
        let session = res.headers()["mcp-session-id"]
            .to_str()
            .unwrap()
            .to_string();
        let body = json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call",
            "params": {"name": "publish", "arguments": {"contract": "clax@1.0", "html": "<h1>x</h1>", "title": title}}});
        let text = post(body, Some(&session))
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        let line = text
            .lines()
            .find_map(|l| l.strip_prefix("data: "))
            .unwrap_or(&text);
        let v: Value = serde_json::from_str(line).unwrap();
        let out: Value =
            serde_json::from_str(v["result"]["content"][0]["text"].as_str().unwrap_or("{}"))
                .unwrap_or(json!({}));
        if v["result"]["isError"] == true {
            return Err(out["error"]["code"]
                .as_str()
                .unwrap_or("unknown")
                .to_string());
        }
        Ok(out["artifact_id"]
            .as_str()
            .or(out["artifact"]["id"].as_str())
            .unwrap_or_else(|| panic!("{out}"))
            .to_string())
    }
}

fn cookie_of(res: &reqwest::Response, name: &str) -> Option<String> {
    res.headers()
        .get_all(SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find_map(|c| c.strip_prefix(&format!("{name}=")))
        .map(|c| c.split(';').next().unwrap().to_string())
        .filter(|c| !c.is_empty())
}

impl Site {
    /// The artifacts `session` lists (`/api/artifacts`' `artifacts`
    /// array), as the server returns them.
    async fn listing(&self, session: &str) -> Vec<Value> {
        let v: Value = self
            .get("/api/artifacts", Some(session))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        v["artifacts"].as_array().unwrap().clone()
    }
}

#[tokio::test]
async fn a_new_github_person_starts_with_the_quickstart() {
    let site = Site::with_quickstart("a").await;
    site.account(1, "theowner", None);
    let owner = site.sign_in(1).await.unwrap();
    let mine = site.listing(&owner).await;
    assert_eq!(mine.len(), 1, "{mine:?}");
    assert_eq!(mine[0]["title"], clax_core::quickstart::TITLE);
    site.account(2, "grace", Some("Grace Hopper"));
    let grace = site.sign_in(2).await.unwrap();
    let pid = pid_of(&site, &grace).await;
    let list = site.listing(&grace).await;
    assert_eq!(list.len(), 1, "{list:?}");
    assert_eq!(list[0]["title"], clax_core::quickstart::TITLE);
    assert_eq!(list[0]["pinned"], true);
    // The listing names no maker: the person's quickstart row holds it.
    let held = site.ts.store.quickstart_of(Some(&pid)).unwrap().unwrap();
    assert_eq!(
        held.artifact_id.as_ref().map(|a| a.to_string()).as_deref(),
        list[0]["id"].as_str()
    );
    // Clax approved exactly what it seeded: nothing waits, all is in force.
    let id = held.artifact_id.unwrap();
    assert_eq!(clax_approval(&site, &id), 1);
    assert_eq!(site.ts.store.pending_capabilities(&id).unwrap(), None);
    assert_eq!(
        site.ts.store.capabilities_in_force(&id).unwrap(),
        site.ts.store.version_capabilities(id.as_str(), 1).unwrap()
    );
    // Another sign-in of the same member makes no second one, and the
    // owner's listing holds their own copy alone.
    let again = site.sign_in(2).await.unwrap();
    assert_eq!(site.listing(&again).await.len(), 1);
    let owner = site.sign_in(1).await.unwrap();
    let again = site.listing(&owner).await;
    assert_eq!(again.len(), 1, "{again:?}");
    assert_eq!(again[0]["id"], mine[0]["id"]);
    assert_ne!(again[0]["id"], list[0]["id"]);
}

#[tokio::test]
async fn a_quickstart_is_made_for_a_member_at_a_cap_of_zero_and_counts_toward_it_not() {
    let site = Site::build(0, Some("a"), None).await;
    site.account(2, "grace", None);
    let grace = site.sign_in(2).await.unwrap();
    let list = site.listing(&grace).await;
    assert_eq!(list.len(), 1, "{list:?}");
    assert_eq!(list[0]["title"], clax_core::quickstart::TITLE);
    let token = site.token(&grace).await;
    assert_eq!(
        site.publish(&token, "Mine").await,
        Err("quota_exceeded".to_string())
    );
}

#[tokio::test]
async fn a_returning_person_gets_the_new_release() {
    let site = Site::with_quickstart("a").await;
    site.account(2, "grace", None);
    let grace = site.sign_in(2).await.unwrap();
    let pid = pid_of(&site, &grace).await;
    let list = site.listing(&grace).await;
    assert_eq!(list.len(), 1, "{list:?}");
    let id = list[0]["id"].as_str().unwrap().to_string();
    let before = site.ts.store.quickstart_of(Some(&pid)).unwrap().unwrap();
    assert_eq!(before.version_n, Some(1));

    // The daemon restarts carrying release b; her next sign-in moves it.
    let site = site.restarted_with_quickstart("b").await;
    site.account(2, "grace", None);
    let grace = site.sign_in(2).await.unwrap();
    let after = site.ts.store.quickstart_of(Some(&pid)).unwrap().unwrap();
    assert_eq!(
        after.artifact_id.as_ref().map(|a| a.to_string()),
        Some(id.clone())
    );
    assert_eq!(after.version_n, Some(2));
    assert_ne!(after.release, before.release);
    let aid = after.artifact_id.clone().unwrap();
    assert_eq!(clax_approval(&site, &aid), 2, "the update is approved");
    assert_eq!(site.ts.store.pending_capabilities(&aid).unwrap(), None);
    let list = site.listing(&grace).await;
    assert_eq!(list.len(), 1, "{list:?}");
    assert_eq!(list[0]["id"], id);
}

/// A new account's first sign-in from the landing page (`next=/start/`)
/// returns to the person's own quickstart; every later one, each from a
/// browser of no session as a new device's, opens the gallery. Any other
/// `next`, one like it included, keeps its destination, and none leaves
/// the origin.
#[tokio::test]
async fn a_sign_in_from_the_landing_page_returns_to_the_persons_quickstart_once() {
    let site = Site::with_quickstart("a").await;
    site.account(2, "grace", None);
    let (grace, to) = site.sign_in_next(2, "/start/").await;
    let pid = pid_of(&site, &grace).await;
    let id = site
        .ts
        .store
        .quickstart_of(Some(&pid))
        .unwrap()
        .unwrap()
        .artifact_id
        .unwrap();
    assert_eq!(to, format!("/a/{}", id.as_str()));
    // Returning, from any browser, she lands in her gallery; signing in
    // elsewhere keeps its place.
    assert_eq!(site.sign_in_next(2, "/start/").await.1, "/");
    assert_eq!(site.sign_in_next(2, "/start/").await.1, "/");
    site.sign_in(2).await.unwrap();
    let port = site.ts.addr.port();
    let cases = [
        ("/a/7q3k9mzx2b4t".to_string(), "/a/7q3k9mzx2b4t"),
        ("/start/index.html".into(), "/start/index.html"),
        (
            "/start/?next=https://evil.example/".into(),
            "/start/?next=https://evil.example/",
        ),
        ("/start".into(), "/start"),
        ("//start/".into(), "/"),
        ("//evil.example/start/".into(), "/"),
        ("https://evil.example/start/".into(), "/"),
        (format!("http://localhost:{port}/start/"), "/"),
    ];
    for (next, want) in cases {
        assert_eq!(site.sign_in_next(2, &next).await.1, want, "{next:?}");
    }
}

/// Only a person's first sign-in opens their quickstart: one whose first
/// was not from the landing page has a quickstart, and every sign-in of
/// theirs from the landing page opens the gallery.
#[tokio::test]
async fn a_person_who_first_signed_in_elsewhere_is_taken_to_the_gallery() {
    let site = Site::with_quickstart("a").await;
    site.account(4, "ivy", None);
    let ivy = site.sign_in(4).await.unwrap();
    let pid = pid_of(&site, &ivy).await;
    let seeded = site.ts.store.quickstart_of(Some(&pid)).unwrap().unwrap();
    assert!(seeded.artifact_id.is_some(), "her first sign-in made it");
    assert_eq!(site.sign_in_next(4, "/tags").await.1, "/tags");
    assert_eq!(site.sign_in_next(4, "/start/").await.1, "/");
    assert_eq!(site.sign_in_next(4, "/start/").await.1, "/");
}

/// The site's owner signing in from the landing page lands on their own
/// quickstart the first time, as anyone else does.
#[tokio::test]
async fn the_owner_signing_in_from_the_landing_page_lands_on_their_own_quickstart() {
    let site = Site::with_quickstart("a").await;
    site.account(1, "theowner", None);
    let (owner, to) = site.sign_in_next(1, "/start/").await;
    assert_eq!(site.me(&owner).await["person"]["owner"], json!(true));
    let id = site
        .ts
        .store
        .quickstart_of(None)
        .unwrap()
        .unwrap()
        .artifact_id
        .expect("the owner's quickstart");
    let page = format!("/a/{}", id.as_str());
    assert_eq!(to, page);
    let list = site.listing(&owner).await;
    assert_eq!(list.len(), 1, "{list:?}");
    assert_eq!(list[0]["id"], id.as_str());
    // Returning, from any browser, they land in their gallery.
    assert_eq!(site.sign_in_next(1, "/start/").await.1, "/");
}

/// Without a quickstart release (none carried, or `[gallery] quickstart =
/// false`), a sign-in from the landing page opens the gallery.
#[tokio::test]
async fn without_a_quickstart_a_sign_in_from_the_landing_page_opens_the_gallery() {
    let site = Site::new(2).await;
    site.account(2, "grace", None);
    assert_eq!(site.sign_in_next(2, "/start/").await.1, "/");
    assert_eq!(site.sign_in_next(2, "/start/").await.1, "/");
}

/// The version of `id`'s approval, which Clax recorded.
fn clax_approval(site: &Site, id: &clax_core::ArtifactId) -> u32 {
    let a = site
        .ts
        .store
        .capability_approval(id)
        .unwrap()
        .expect("Clax approved what it wrote");
    assert_eq!(a.by, "clax");
    a.version
}

async fn pid_of(site: &Site, session: &str) -> String {
    site.me(session).await["person"]["public_id"]
        .as_str()
        .unwrap()
        .to_string()
}

#[tokio::test]
async fn github_signs_in_the_owner_and_makes_members_of_their_own_space() {
    let site = Site::new(2).await;
    // The instance's owner row, made by setup under a placeholder name.
    let setup: Value = site
        .http
        .post(format!("{}/api/hosted/setup", site.ts.base))
        .header(HOST, &site.host)
        .header(ORIGIN, format!("http://{}", site.host))
        .json(&json!({"secret": SECRET, "name": "Placeholder"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let owner_pid = setup["person"]["public_id"].as_str().unwrap().to_string();
    let me = site.me("").await;
    assert_eq!(me["github"], json!(true));

    // The owner's login (in another case) is the owner, named from GitHub.
    site.account(1, "theowner", Some("Alex K"));
    let owner = site.sign_in(1).await.unwrap();
    let me = site.me(&owner).await;
    assert_eq!(me["person"]["owner"], json!(true), "{me}");
    assert_eq!(me["person"]["public_id"], json!(owner_pid));
    assert_eq!(me["person"]["display_name"], json!("Alex K"));
    let owners = site
        .ts
        .publish("Owner's plan", &[("index.html", "<h1>p</h1>")])
        .await;
    let owners = owners["artifact"]["id"].as_str().unwrap().to_string();
    assert_eq!(site.fake.verifiers.lock().unwrap()[0].len(), 43);

    // Anyone else is a new member, who publishes and sees only their own.
    site.account(2, "grace", Some("Grace Hopper"));
    let grace = site.sign_in(2).await.unwrap();
    let me = site.me(&grace).await;
    assert_eq!(me["person"]["owner"], json!(false));
    assert_eq!(me["person"]["display_name"], json!("Grace Hopper"));
    let grace_pid = me["person"]["public_id"].as_str().unwrap().to_string();
    let token = site.token(&grace).await;
    let graces = site.publish(&token, "Grace's notes").await.unwrap();
    let (s, _) = site
        .get(&format!("/api/artifacts/{owners}"), Some(&grace))
        .send()
        .await
        .map(|r| (r.status().as_u16(), ()))
        .unwrap();
    assert_eq!(s, 404);
    let list: Value = site
        .get("/api/artifacts", Some(&grace))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ids: Vec<&str> = list["artifacts"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|a| a["id"].as_str())
        .collect();
    assert_eq!(ids, vec![graces.as_str()]);

    // Another member sees neither's.
    site.account(3, "bob", None);
    let bob = site.sign_in(3).await.unwrap();
    assert_eq!(site.me(&bob).await["person"]["display_name"], json!("bob"));
    let s = site
        .get(&format!("/api/artifacts/{graces}"), Some(&bob))
        .send()
        .await
        .unwrap()
        .status();
    assert_eq!(s, 404);

    // Returning signs in as the same person.
    let again = site.sign_in(2).await.unwrap();
    assert_eq!(
        site.me(&again).await["person"]["public_id"],
        json!(grace_pid)
    );

    // A member's artifacts are capped; the owner's are not.
    site.publish(&token, "Second").await.unwrap();
    assert_eq!(
        site.publish(&token, "Third").await,
        Err("quota_exceeded".to_string())
    );
    // A brief started in the browser counts against the same cap, and
    // leaves nothing behind when refused.
    let res = site
        .http
        .post(format!("{}/api/artifacts:new", site.ts.base))
        .header(HOST, &site.host)
        .header(ORIGIN, format!("http://{}", site.host))
        .header(COOKIE, &grace)
        .json(&json!({"title": "Third", "brief": "A chart"}))
        .send()
        .await
        .unwrap();
    let status = res.status().as_u16();
    let v: Value = res.json().await.unwrap();
    assert_eq!(
        (status, v["error"]["code"].as_str()),
        (403, Some("quota_exceeded")),
        "{v}"
    );
    let list: Value = site
        .get("/api/artifacts", Some(&grace))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(list["artifacts"].as_array().unwrap().len(), 2, "{list}");

    // People shows each person's GitHub login; revoking blocks the account.
    let people: Value = site
        .ts
        .authed(site.ts.client.get(format!("{}/api/people", site.ts.base)))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let logins: Vec<&str> = people["people"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["github"]["login"].as_str())
        .collect();
    assert_eq!(logins, vec!["grace", "bob"]);
    let s = site
        .http
        .delete(format!("{}/api/people/{grace_pid}", site.ts.base))
        .header(HOST, &site.host)
        .header(ORIGIN, format!("http://{}", site.host))
        .header(COOKIE, &owner)
        .send()
        .await
        .unwrap()
        .status();
    assert!(s.is_success(), "{s}");
    assert_eq!(site.sign_in(2).await, Err(403));
    assert_eq!(site.me(&again).await["signed_in"], json!(false));

    // Someone who takes the owner's login later is not the owner.
    site.account(9, "TheOwner", None);
    assert_eq!(site.sign_in(9).await, Err(403));
}

#[tokio::test]
async fn a_forged_or_missing_state_signs_no_one_in_and_sign_ups_are_rate_limited() {
    let site = Site::new(200).await;
    site.account(5, "eve", None);
    let (state, flow) = site.start().await;
    for (q, cookie) in [
        (
            format!("code=code-5&state=not-{state}"),
            Some(flow.as_str()),
        ),
        (format!("code=code-5&state={state}"), None),
        ("code=code-5".to_string(), Some(flow.as_str())),
    ] {
        let res = site
            .get(&format!("/auth/github/callback?{q}"), cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 400, "{q}");
        assert!(cookie_of(&res, "clax_session").is_none());
        assert!(res.text().await.unwrap().contains("Sign in again"));
    }
    // A flow cookie past its ten minutes is refused too.
    let (state, flow) = site.start().await;
    site.clock.advance(601);
    let res = site
        .get(
            &format!("/auth/github/callback?code=code-5&state={state}"),
            Some(&flow),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 400);
    // Five new accounts from one address at once; the sixth waits.
    for id in 10..15 {
        site.account(id, &format!("user{id}"), None);
        // Within the sign-up limit's ten minutes per attempt.
        site.sign_in(id).await.unwrap();
    }
    site.account(15, "user15", None);
    assert_eq!(site.sign_in(15).await, Err(429));
    // A known account still signs in.
    site.sign_in(10).await.unwrap();
}

/// A sign-in started with `next` returns there when it is a path on the
/// public origin; an absolute, scheme-relative, backslashed or otherwise
/// foreign one returns to the gallery.
#[tokio::test]
async fn a_github_sign_in_returns_to_a_safe_next_and_nowhere_else() {
    let site = Site::new(200).await;
    let back = "/site-signin?host=abc.localhost&next=%2Fp%3Fq%3D1&state=s1";
    let cases = [
        (back, back),
        ("/a/7q3k9mzx2b4t", "/a/7q3k9mzx2b4t"),
        ("https://evil.example/", "/"),
        ("//evil.example/x", "/"),
        ("/\\evil.example", "/"),
        ("\\evil.example", "/"),
        ("/\tevil", "/"),
        ("javascript:alert(1)", "/"),
        ("evil.example", "/"),
        ("/caf\u{e9}", "/"),
        // Nor to a route that starts a sign-in: this page's own
        // navigation there would pass for the person's.
        ("/auth/bluesky?hint=mallory.test", "/"),
        ("/a/../auth/blue%73ky?hint=mallory.test", "/"),
        ("", "/"),
    ];
    // One account, new at the first sign-in and known after.
    let id = 100;
    site.account(id, "ada", None);
    for (next, want) in cases {
        site.clock.advance(60);
        let q = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("next", next)
            .finish();
        let (state, flow) = site.start_at(&format!("/auth/github?{q}")).await;
        let res = site
            .get(
                &format!("/auth/github/callback?code=code-{id}&state={state}"),
                Some(&flow),
            )
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 200, "{next:?}");
        assert!(cookie_of(&res, "clax_session").is_some(), "{next:?}");
        assert_eq!(hop_target(res).await, want, "{next:?}");
    }
}

/// `/auth/{connection}` and its callback dispatch through the connections
/// the daemon offers, which `/api/hosted/me` lists in order; any other is
/// not there.
#[tokio::test]
async fn sign_in_dispatches_to_the_connections_offered_and_me_lists_them() {
    let site = Site::new(200).await;
    let me = site.me("").await;
    assert_eq!(
        (&me["connections"], &me["github"]),
        (
            &json!([{"id": "github", "protocol": "github", "label": "GitHub", "needs_handle": false}]),
            &json!(true)
        ),
        "{me}"
    );
    for path in [
        "/auth/bluesky",
        "/auth/bluesky/callback?code=c&state=s",
        "/auth/acme-okta",
    ] {
        let res = site.get(path, None).send().await.unwrap();
        assert_eq!(res.status(), 404, "{path}");
    }
    // The flow cookie is the connection's own: host-only, HttpOnly, Lax,
    // ten minutes.
    let res = site.get("/auth/github", None).send().await.unwrap();
    assert_eq!(res.status(), 303);
    let set = res
        .headers()
        .get_all(SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|c| c.starts_with("clax_flow_github="))
        .expect("the flow cookie")
        .to_string();
    for attr in ["Path=/", "Max-Age=600", "HttpOnly", "SameSite=Lax"] {
        assert!(set.contains(attr), "{attr} in {set}");
    }
    // A hint means nothing to a connection that takes none: GitHub is sent
    // what it is sent without one.
    let res = site
        .get("/auth/github?hint=Someone", None)
        .send()
        .await
        .unwrap();
    let to = url::Url::parse(res.headers()[LOCATION].to_str().unwrap()).unwrap();
    let mut names: Vec<_> = to.query_pairs().map(|(k, _)| k.into_owned()).collect();
    names.sort();
    assert_eq!(
        names,
        [
            "allow_signup",
            "client_id",
            "code_challenge",
            "code_challenge_method",
            "redirect_uri",
            "scope",
            "state"
        ]
    );
    assert!(!to.as_str().to_lowercase().contains("someone"), "{to}");
    // Nor has it a form to start from.
    let res = site
        .http
        .post(format!("{}/auth/github", site.ts.base))
        .header(HOST, &site.host)
        .header(ORIGIN, format!("http://{}", site.host))
        .form(&[("next", "/")])
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 405);
    assert!(!res.headers().contains_key(SET_COOKIE));
}

/// A hosted daemon with no connection lists none, and offers no GitHub.
#[tokio::test]
async fn a_daemon_without_connections_lists_none() {
    let clock = Arc::new(ManualClock::at("2026-10-14T10:00:00Z"));
    let ts = TestServer::spawn_hosted(clock, Some(SECRET)).await;
    let host = format!("localhost:{}", ts.addr.port());
    let me: Value = reqwest::Client::new()
        .get(format!("{}/api/hosted/me", ts.base))
        .header(HOST, &host)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        (&me["connections"], &me["github"]),
        (&json!([]), &json!(false))
    );
    let res = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
        .get(format!("{}/auth/github", ts.base))
        .header(HOST, &host)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 404);
}

/// A failed sign-in's page names its connection, and its "Sign in again"
/// keeps the flow's `next`.
#[tokio::test]
async fn a_failed_sign_in_names_its_connection_and_tries_again_toward_next() {
    let site = Site::new(200).await;
    let (state, flow) = site.start_at("/auth/github?next=%2Fa%2Fx").await;
    let res = site
        .get(
            &format!("/auth/github/callback?error=access_denied&state={state}"),
            Some(&flow),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 403);
    assert!(
        res.headers()
            .get_all(SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .any(|c| c.starts_with("clax_flow_github=;") && c.contains("Max-Age=0")),
        "the flow cookie is cleared"
    );
    let page = res.text().await.unwrap();
    assert!(page.contains("GitHub did not sign you in."), "{page}");
    assert!(
        page.contains("<a href=\"/auth/github?next=%2Fa%2Fx\">Sign in again with GitHub</a>"),
        "{page}"
    );
}

/// A next the sign-in may return to, too long for the flow cookie once its
/// JSON escapes it, is given up for `/`: the sign-in still starts.
#[tokio::test]
async fn a_next_too_long_for_the_flow_cookie_signs_in_toward_home() {
    let site = Site::new(200).await;
    let next = format!("%2F{}", "%22".repeat(2_047));
    let (state, flow) = site.start_at(&format!("/auth/github?next={next}")).await;
    site.account(7, "octo-cat", None);
    let res = site
        .get(
            &format!("/auth/github/callback?code=code-7&state={state}"),
            Some(&flow),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(hop_target(res).await, "/");
}

/// A sign-in from a browser that already holds a session ends that session
/// and says so, so what was made from it ends too; other browsers' stay.
#[tokio::test]
async fn a_sign_in_ends_the_session_the_browser_held() {
    let site = Site::new(200).await;
    site.account(2, "grace", None);
    site.account(3, "ada", None);
    let elsewhere = site.sign_in(2).await.unwrap();
    let held = site.sign_in(2).await.unwrap();
    let mut events = site.ts.events.subscribe();
    site.clock.advance(60);
    let (state, flow) = site.start().await;
    let res = site
        .get(
            &format!("/auth/github/callback?code=code-3&state={state}"),
            Some(&format!("{flow}; {held}")),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let ada = format!("clax_session={}", cookie_of(&res, "clax_session").unwrap());
    assert_eq!(site.me(&held).await["signed_in"], false);
    assert_eq!(site.me(&elsewhere).await["signed_in"], true);
    assert_eq!(site.me(&ada).await["signed_in"], true);
    assert_ne!(pid_of(&site, &ada).await, pid_of(&site, &elsewhere).await);
    let ended = clax_core::events::AccessOf::Browser(clax_core::secret::sha256_hex(
        held.strip_prefix("clax_session=").unwrap(),
    ));
    let mut announced = false;
    while let Ok(e) = events.try_recv() {
        if let clax_core::Event::Access {
            artifact_id: None,
            of,
        } = e.event
        {
            announced |= of.contains(&ended);
        }
    }
    assert!(announced, "the ended session was announced");
}

/// A member whose GitHub login becomes the one `owner_github` names is the
/// owner from their next sign-in, and the account they had is folded into
/// the owner's: what it made is the owner's, its open session and its
/// agent's token end, and the daemon announces each.
#[tokio::test]
async fn a_members_account_folds_into_the_owners_when_its_login_is_designated() {
    let site = Site::new(200).await;
    site.account(5, "sam", None);
    let member = site.sign_in(5).await.unwrap();
    assert_eq!(site.me(&member).await["person"]["owner"], json!(false));
    let former = pid_of(&site, &member).await;
    let token = site.token(&member).await;
    let made = site.publish(&token, "Sam's page").await.unwrap();
    let mut events = site.ts.events.subscribe();

    site.account(5, "TheOwner", None);
    let owner = site.sign_in(5).await.unwrap();
    let me = site.me(&owner).await;
    assert_eq!(me["person"]["owner"], json!(true), "{me}");
    assert_ne!(pid_of(&site, &owner).await, former);
    assert_eq!(site.me(&member).await["signed_in"], false);
    assert!(
        site.listing(&owner)
            .await
            .iter()
            .any(|a| a["id"] == json!(made)),
        "what the account made is the owner's"
    );
    let res = site
        .http
        .get(format!("{}/api/artifacts", site.ts.base))
        .header(HOST, &site.host)
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_ne!(res.status(), 200, "the account's agent token ended");
    let gone = clax_core::events::AccessOf::Person(former.clone());
    let (mut access, mut rows) = (false, false);
    while let Ok(e) = events.try_recv() {
        match e.event {
            clax_core::Event::Access {
                artifact_id: None,
                of,
            } => access |= of.contains(&gone),
            clax_core::Event::SiteRows { artifact_id } => rows |= artifact_id == made,
            _ => {}
        }
    }
    assert!(
        access,
        "the former account's access was announced as changed"
    );
    assert!(rows, "the clax it made takes its rows again");
}

/// A sign-in the store cannot finish, whether it fails looking the identity
/// up or writing it, answers the failure page with a way to try again.
#[tokio::test]
async fn a_sign_in_the_store_fails_answers_the_failure_page() {
    let site = Site::new(200).await;
    site.account(2, "grace", None);
    let db = rusqlite::Connection::open(site.ts.home.db_path()).unwrap();
    for (breaks, mends) in [
        (
            "ALTER TABLE identities RENAME TO identities_away",
            "ALTER TABLE identities_away RENAME TO identities",
        ),
        (
            "CREATE TRIGGER no_identity BEFORE INSERT ON identities
             BEGIN SELECT RAISE(ABORT, 'no'); END",
            "DROP TRIGGER no_identity",
        ),
    ] {
        site.clock.advance(60);
        let (state, flow) = site.start_at("/auth/github?next=%2Fa%2Fx").await;
        db.execute_batch(breaks).unwrap();
        let res = site
            .get(
                &format!("/auth/github/callback?code=code-2&state={state}"),
                Some(&flow),
            )
            .send()
            .await
            .unwrap();
        db.execute_batch(mends).unwrap();
        assert_eq!(res.status(), 500, "{breaks}");
        assert!(cookie_of(&res, "clax_session").is_none(), "{breaks}");
        assert!(
            res.headers()
                .get_all(SET_COOKIE)
                .iter()
                .filter_map(|v| v.to_str().ok())
                .any(|c| c.starts_with("clax_flow_github=;") && c.contains("Max-Age=0")),
            "the flow cookie is cleared: {breaks}"
        );
        assert!(
            res.headers()["content-type"]
                .to_str()
                .unwrap()
                .starts_with("text/html"),
            "{breaks}"
        );
        let page = res.text().await.unwrap();
        assert!(page.contains("This sign-in could not finish."), "{page}");
        assert!(
            page.contains("<a href=\"/auth/github?next=%2Fa%2Fx\">Sign in again with GitHub</a>"),
            "{page}"
        );
    }
    site.sign_in(2).await.unwrap();
}
