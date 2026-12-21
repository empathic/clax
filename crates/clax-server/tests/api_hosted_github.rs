//! GitHub sign-in on a hosted daemon (`clax_server::github`), against a
//! fake GitHub: the owner's login signs in as the owner, anyone else as a
//! person of their own, made at their first sign-in, whose rights reach
//! only what they made; a blocked account and a forged state are refused;
//! sign-ups are rate limited and members' artifacts capped.

use axum::extract::{Form, State};
use axum::http::HeaderMap;
use axum::routing::{get, post};
use clax_core::working::ManualClock;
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
            let github = clax_http::github::GitHub::new(
                "the-client",
                "the-client-secret",
                Some("TheOwner"),
                Some(&gh),
                Some(&gh),
            );
            let h = clax_http::hosted::Hosted::new(&origin, Some(SECRET))
                .unwrap()
                .with_clock(limits)
                .with_github(github, max_artifacts);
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
        let cookie = cookie_of(&res, "clax_github").expect("a flow cookie");
        (q["state"].clone(), format!("clax_github={cookie}"))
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

/// A sign-in from the landing page (`next=/start/`) returns to the person's
/// own quickstart while it is a live artifact of theirs, and to the
/// gallery once it is not; any other `next`, one like it included, keeps
/// its destination, and none leaves the origin.
#[tokio::test]
async fn a_sign_in_from_the_landing_page_returns_to_the_persons_quickstart() {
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
    let page = format!("/a/{}", id.as_str());
    assert_eq!(to, page);
    // Returning, she lands in it again; signing in elsewhere keeps its place.
    assert_eq!(site.sign_in_next(2, "/start/").await.1, page);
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

    // Once she deletes it, the landing page's sign-in opens her gallery.
    site.ts
        .store
        .delete_artifact(&clax_core::audit::AuditCtx::DAEMON, &id)
        .unwrap();
    assert_eq!(site.sign_in_next(2, "/start/").await.1, "/");
}

/// The site's owner signing in from the landing page lands on their own
/// quickstart, as anyone else does.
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
    // Returning, they land in it again.
    assert_eq!(site.sign_in_next(1, "/start/").await.1, page);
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

/// Where a sign-in's answer goes on to: the page that goes there itself, as
/// a same-origin navigation (`clax_server::github::hop_page`), with the
/// path in its `data-next`, its script and its refresh alike.
async fn hop_target(res: reqwest::Response) -> String {
    assert!(
        res.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/html")
    );
    assert_eq!(res.headers()["x-frame-options"], "DENY");
    assert_eq!(res.headers()["cache-control"], "no-store");
    let html = res.text().await.unwrap();
    let at = html.find("data-next=\"").expect("data-next") + "data-next=\"".len();
    let next = &html[at..at + html[at..].find('"').unwrap()];
    assert!(
        html.contains(&format!("content=\"0;url={next}\"")),
        "{html}"
    );
    let unescaped = next
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">");
    assert!(
        html.contains(&format!(
            "location.replace({})",
            serde_json::to_string(&unescaped)
                .unwrap()
                .replace('<', "\\u003c")
                .replace('>', "\\u003e")
                .replace('&', "\\u0026")
        )),
        "{html}"
    );
    unescaped
}

#[tokio::test]
async fn hosted_me_and_signin_links_expose_github_login() {
    let site = Site::new(200).await;
    site.account(1, "TheOwner", Some("Ada Lovelace"));
    site.account(2, "sam", Some("Sam Lee"));
    let owner_session = site.sign_in(1).await.unwrap();
    let sam_session = site.sign_in(2).await.unwrap();

    let owner_me = site.me(&owner_session).await;
    assert_eq!(owner_me["person"]["owner"], true, "{owner_me}");
    assert_eq!(owner_me["person"]["github_login"], "TheOwner", "{owner_me}");
    let sam_me = site.me(&sam_session).await;
    assert_eq!(sam_me["person"]["owner"], false, "{sam_me}");
    assert_eq!(sam_me["person"]["github_login"], "sam", "{sam_me}");

    // One-use sign-in link peek carries github_login.
    let link_res: Value = site
        .http
        .post(format!("{}/api/hosted/signin-links", site.ts.base))
        .header(HOST, &site.host)
        .header(ORIGIN, format!("http://{}", site.host))
        .header(COOKIE, &sam_session)
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let code = link_res["url"]
        .as_str()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap();
    let peek: Value = site
        .get(&format!("/api/hosted/signin-links/{code}"), None)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(peek["github_login"], "sam", "{peek}");

    // An invite-redeemed person has github_login = null.
    let inv: Value = site
        .http
        .post(format!("{}/api/people/invites", site.ts.base))
        .header(HOST, &site.host)
        .header(ORIGIN, format!("http://{}", site.host))
        .header(COOKIE, &owner_session)
        .json(&json!({"name": "Invited Mia"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let inv_code = inv["invite"]["url"]
        .as_str()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap();
    let acc = site
        .http
        .post(format!(
            "{}/api/hosted/invites/{inv_code}/accept",
            site.ts.base
        ))
        .header(HOST, &site.host)
        .header(ORIGIN, format!("http://{}", site.host))
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(acc.status(), 200);
    let mia_session = format!(
        "clax_session={}",
        cookie_of(&acc, "clax_session").expect("invite session")
    );
    let mia_me = site.me(&mia_session).await;
    assert!(mia_me["person"]["github_login"].is_null(), "{mia_me}");
}

#[tokio::test]
async fn waitlist_captures_emails_with_csrf_rate_limit_and_admin_listing() {
    let site = Site::new(200).await;
    site.account(1, "TheOwner", Some("Ada"));
    site.account(2, "sam", Some("Sam"));
    let owner_session = site.sign_in(1).await.unwrap();
    let sam_session = site.sign_in(2).await.unwrap();
    let owner_token = site.token(&owner_session).await;
    let origin = format!("http://{}", site.host);

    // Wrong / missing Origin is rejected 403 forbidden_origin.
    let bad_origin = site
        .http
        .post(format!("{}/api/hosted/waitlist", site.ts.base))
        .header(HOST, &site.host)
        .header(ORIGIN, "https://evil.example")
        .json(&json!({"email": "a@example.com"}))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_origin.status(), 403);
    let body: Value = bad_origin.json().await.unwrap();
    assert_eq!(body["error"]["code"], "forbidden_origin");

    // Authorization header is rejected 403 browser_required.
    let with_auth = site
        .http
        .post(format!("{}/api/hosted/waitlist", site.ts.base))
        .header(HOST, &site.host)
        .header(ORIGIN, &origin)
        .header("authorization", format!("Bearer {owner_token}"))
        .json(&json!({"email": "a@example.com"}))
        .send()
        .await
        .unwrap();
    assert_eq!(with_auth.status(), 403);

    // Invalid email rejected 400 invalid_email.
    let bad_email = site
        .http
        .post(format!("{}/api/hosted/waitlist", site.ts.base))
        .header(HOST, &site.host)
        .header(ORIGIN, &origin)
        .json(&json!({"email": "not-an-email"}))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_email.status(), 400);
    let body: Value = bad_email.json().await.unwrap();
    assert_eq!(body["error"]["code"], "invalid_email");

    // Valid submissions and case-duplicate idempotency (burst of 5 allowed, 6th rate-limited).
    // Note: the invalid_email request above already consumed 1 of the 5 burst tokens.
    let mut statuses = Vec::new();
    for email in [
        "Alice@Example.com",
        "alice@example.com",
        "bob@example.com",
        "carol@example.com",
        "dave@example.com",
    ] {
        let res = site
            .http
            .post(format!("{}/api/hosted/waitlist", site.ts.base))
            .header(HOST, &site.host)
            .header(ORIGIN, &origin)
            .json(&json!({"email": email}))
            .send()
            .await
            .unwrap();
        let st = res.status().as_u16();
        if st == 200 {
            assert_eq!(
                res.headers()
                    .get(reqwest::header::CACHE_CONTROL)
                    .and_then(|v| v.to_str().ok()),
                Some("no-store")
            );
            let v: Value = res.json().await.unwrap();
            assert_eq!(v, json!({"ok": true}));
        }
        statuses.push(st);
    }
    assert_eq!(statuses, vec![200, 200, 200, 200, 429]);

    // GET /api/admin/waitlist authorization matrix:
    // Anonymous -> 401
    let anon_res = site.get("/api/admin/waitlist", None).send().await.unwrap();
    assert_eq!(anon_res.status(), 401);
    // Non-admin member -> 403
    let member_res = site
        .get("/api/admin/waitlist", Some(&sam_session))
        .send()
        .await
        .unwrap();
    assert_eq!(member_res.status(), 403);
    // Owner agent token -> 403
    let agent_res = site
        .http
        .get(format!("{}/api/admin/waitlist", site.ts.base))
        .header(HOST, &site.host)
        .header("authorization", format!("Bearer {owner_token}"))
        .send()
        .await
        .unwrap();
    assert_eq!(agent_res.status(), 403);

    // Owner browser -> 200 with 3 distinct deduplicated entries + view.admin audit event.
    let admin_res = site
        .get("/api/admin/waitlist?limit=2&offset=0", Some(&owner_session))
        .send()
        .await
        .unwrap();
    assert_eq!(admin_res.status(), 200);
    let page: Value = admin_res.json().await.unwrap();
    assert_eq!(page["total"], 3, "{page}");
    assert_eq!(page["entries"].as_array().unwrap().len(), 2, "{page}");
    assert_eq!(page["next_offset"], 2, "{page}");

    let view_admin_pages: Vec<String> = site
        .ts
        .store
        .events_after(0, 10_000)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == "view.admin")
        .filter_map(|e| {
            serde_json::from_str::<Value>(&e.body)
                .ok()
                .and_then(|v| v["page"].as_str().map(str::to_string))
        })
        .collect();
    assert!(
        view_admin_pages.iter().any(|p| p == "waitlist"),
        "expected view.admin waitlist audit record: {view_admin_pages:?}"
    );
}
