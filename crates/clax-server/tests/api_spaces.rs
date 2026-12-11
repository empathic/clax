//! Shared Spaces HTTP API integration tests (`/api/spaces…`, `POST /api/artifacts { space_id }`,
//! `GET /api/artifacts?space=`, auto-sharing for users and agents, privilege escalation guards,
//! agent restrictions, hosted privacy, and last-admin protection).

use clax_core::working::ManualClock;
use clax_testkit::TestServer;
use reqwest::header::{COOKIE, HOST, ORIGIN, SET_COOKIE};
use serde_json::{Value, json};
use std::sync::Arc;

const SECRET: &str = "spaces setup secret";

async fn json_of(r: reqwest::Response) -> (u16, Value) {
    let status = r.status().as_u16();
    let text = r.text().await.unwrap();
    (status, serde_json::from_str(&text).unwrap_or(json!(text)))
}

fn code(v: &Value) -> &str {
    v["error"]["code"].as_str().unwrap_or_default()
}

struct Site {
    ts: TestServer,
    _clock: Arc<ManualClock>,
    origin: String,
}

#[derive(Clone, Default)]
struct Browser {
    cookie: Option<String>,
}

impl Site {
    async fn new() -> Site {
        let clock = Arc::new(ManualClock::at("2026-10-12T10:00:00Z"));
        let ts = TestServer::spawn_hosted(clock.clone(), Some(SECRET)).await;
        let origin = format!("http://localhost:{}", ts.addr.port());
        Site {
            ts,
            _clock: clock,
            origin,
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.ts.base)
    }

    fn req(&self, b: &Browser, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        let mut r = self
            .ts
            .client
            .request(method.clone(), self.url(path))
            .header(HOST, format!("localhost:{}", self.ts.addr.port()));
        if method != reqwest::Method::GET {
            r = r.header(ORIGIN, &self.origin);
        }
        if let Some(c) = &b.cookie {
            r = r.header(COOKIE, format!("clax_session={c}"));
        }
        r
    }

    async fn get(&self, b: &Browser, path: &str) -> (u16, Value) {
        json_of(
            self.req(b, reqwest::Method::GET, path)
                .send()
                .await
                .unwrap(),
        )
        .await
    }

    async fn send(
        &self,
        b: &Browser,
        method: reqwest::Method,
        path: &str,
        body: Value,
    ) -> (u16, Value) {
        let mut r = self.req(b, method, path);
        if !body.is_null() {
            r = r.json(&body);
        }
        json_of(r.send().await.unwrap()).await
    }

    async fn post(&self, b: &Browser, path: &str, body: Value) -> (u16, Value) {
        self.send(b, reqwest::Method::POST, path, body).await
    }

    async fn patch(&self, b: &Browser, path: &str, body: Value) -> (u16, Value) {
        self.send(b, reqwest::Method::PATCH, path, body).await
    }

    async fn delete(&self, b: &Browser, path: &str) -> (u16, Value) {
        self.send(b, reqwest::Method::DELETE, path, json!(null))
            .await
    }

    async fn sign_in(&self, b: &mut Browser, path: &str, body: Value) -> Value {
        let res = self
            .req(b, reqwest::Method::POST, path)
            .json(&body)
            .send()
            .await
            .unwrap();
        let cookie = res
            .headers()
            .get(SET_COOKIE)
            .map(|v| v.to_str().unwrap().to_string())
            .expect("session cookie");
        let (status, v) = json_of(res).await;
        assert_eq!(status, 200, "{path}: {v}");
        b.cookie = Some(
            cookie
                .strip_prefix("clax_session=")
                .unwrap()
                .split(';')
                .next()
                .unwrap()
                .to_string(),
        );
        v
    }

    async fn owner(&self) -> Browser {
        let mut b = Browser::default();
        self.sign_in(
            &mut b,
            "/api/hosted/setup",
            json!({"secret": SECRET, "name": "Ada"}),
        )
        .await;
        b
    }

    async fn member(&self, owner: &Browser, name: &str) -> Browser {
        let (s, v) = self
            .post(owner, "/api/people/invites", json!({"name": name}))
            .await;
        assert_eq!(s, 201, "{v}");
        let code = v["invite"]["url"]
            .as_str()
            .unwrap()
            .rsplit('/')
            .next()
            .unwrap();
        let mut b = Browser::default();
        self.sign_in(
            &mut b,
            &format!("/api/hosted/invites/{code}/accept"),
            json!({}),
        )
        .await;
        b
    }

    async fn pid(&self, b: &Browser) -> String {
        let (_, v) = self.get(b, "/api/hosted/me").await;
        v["person"]["public_id"].as_str().unwrap().to_string()
    }

    /// Mints an agent bearer token + registered session for `b`.
    async fn agent_with_session(&self, b: &Browser, label: &str) -> (String, String, String) {
        let (s, v) = self
            .post(b, "/api/hosted/agent-tokens", json!({"label": label}))
            .await;
        assert_eq!(s, 201, "{v}");
        let token = v["token"].as_str().unwrap().to_string();
        let (s, sv) = self
            .bearer(
                &token,
                reqwest::Method::POST,
                "/api/sessions",
                json!({"harness": "claude", "cwd": "/tmp"}),
                None,
            )
            .await;
        assert_eq!(s, 201, "{sv}");
        let sid = sv["session"]["id"].as_str().unwrap().to_string();
        let secret = sv["session_secret"].as_str().unwrap().to_string();
        (token, sid, secret)
    }

    async fn bearer(
        &self,
        token: &str,
        method: reqwest::Method,
        path: &str,
        body: Value,
        session: Option<(&str, &str)>,
    ) -> (u16, Value) {
        let mut r = self
            .ts
            .client
            .request(method, self.url(path))
            .header(HOST, format!("localhost:{}", self.ts.addr.port()))
            .bearer_auth(token);
        if let Some((sid, sec)) = session {
            r = r
                .header("x-clax-session", sid)
                .header(clax_core::remote::SESSION_SECRET_HEADER, sec);
        }
        if !body.is_null() {
            r = r.json(&body);
        }
        json_of(r.send().await.unwrap()).await
    }

    async fn publish_as(
        &self,
        token: &str,
        sid: &str,
        secret: &str,
        title: &str,
        space_id: Option<&str>,
    ) -> (u16, Value) {
        let mut body = json!({
            "title": title,
            "contract": "clax@1.0",
            "files": {"index.html": {"content": format!("<h1>{title}</h1>"), "encoding": "utf8"}}
        });
        if let Some(sp) = space_id {
            body["space_id"] = json!(sp);
        }
        self.bearer(
            token,
            reqwest::Method::POST,
            "/api/artifacts",
            body,
            Some((sid, secret)),
        )
        .await
    }
}

#[tokio::test]
async fn spaces_crud_auto_sharing_and_revocation_for_users_and_agents() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let mia = site.member(&owner, "Mia").await;
    let sam = site.member(&owner, "Sam").await;
    let leo = site.member(&owner, "Leo").await;
    let (sam_pid, leo_pid) = (site.pid(&sam).await, site.pid(&leo).await);
    let (mia_tok, mia_sid, mia_sec) = site.agent_with_session(&mia, "mia-cli").await;
    let (sam_tok, sam_sid, sam_sec) = site.agent_with_session(&sam, "sam-cli").await;
    let (leo_tok, _, _) = site.agent_with_session(&leo, "leo-cli").await;

    // Mia creates a space and an artifact.
    let (s, v) = site
        .post(
            &mia,
            "/api/spaces",
            json!({"name": "Design", "description": "Team pages"}),
        )
        .await;
    assert_eq!(s, 201, "{v}");
    let sp = v["space"]["id"].as_str().unwrap().to_string();
    let (s, v) = site
        .publish_as(&mia_tok, &mia_sid, &mia_sec, "Spec", None)
        .await;
    assert_eq!(s, 201, "{v}");
    let aid = v["artifact"]["id"].as_str().unwrap().to_string();

    // Add Sam as Editor BEFORE adding the artifact.
    let (s, v) = site
        .post(
            &mia,
            &format!("/api/spaces/{sp}/members"),
            json!({"person": sam_pid, "access": "editor"}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["member"]["access"], "editor");

    // Sam cannot see Mia's artifact yet.
    assert_eq!(
        site.get(&sam, &format!("/api/artifacts/{aid}")).await.0,
        404
    );

    // Direction 1: Mia adds artifact to space -> Sam AND Sam's agent immediately read & update it.
    let (s, v) = site
        .post(
            &mia,
            &format!("/api/spaces/{sp}/artifacts"),
            json!({"artifact_id": aid}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(
        site.get(&sam, &format!("/api/artifacts/{aid}")).await.0,
        200
    );
    let (s, list_v) = site
        .bearer(
            &sam_tok,
            reqwest::Method::GET,
            &format!("/api/artifacts?space={sp}"),
            json!(null),
            None,
        )
        .await;
    assert_eq!(s, 200, "{list_v}");
    assert_eq!(list_v["artifacts"].as_array().unwrap().len(), 1);
    assert_eq!(list_v["artifacts"][0]["id"], aid);
    // Sam's agent can publish v2 (editor role in space).
    let (s, v) = site
        .bearer(
            &sam_tok,
            reqwest::Method::POST,
            &format!("/api/artifacts/{aid}/versions"),
            json!({
                "if_version": 1,
                "files": {"index.html": {"content": "<h1>v2</h1>", "encoding": "utf8"}}
            }),
            Some((&sam_sid, &sam_sec)),
        )
        .await;
    assert_eq!(s, 201, "space editor's agent publishes v2: {v}");
    // Sam's agent cannot delete (editor < admin).
    let (s, _) = site
        .bearer(
            &sam_tok,
            reqwest::Method::DELETE,
            &format!("/api/artifacts/{aid}"),
            json!(null),
            None,
        )
        .await;
    assert_eq!(s, 403);

    // Direction 2: Adding Leo as Viewer AFTER the artifact is in the space immediately shares it.
    assert_eq!(
        site.bearer(
            &leo_tok,
            reqwest::Method::GET,
            &format!("/api/artifacts/{aid}"),
            json!(null),
            None,
        )
        .await
        .0,
        404
    );
    let (s, v) = site
        .post(
            &mia,
            &format!("/api/spaces/{sp}/members"),
            json!({"person": leo_pid, "access": "viewer"}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(
        site.bearer(
            &leo_tok,
            reqwest::Method::GET,
            &format!("/api/artifacts/{aid}"),
            json!(null),
            None,
        )
        .await
        .0,
        200
    );

    // Removing Leo revokes Leo's access immediately.
    let (s, _) = site
        .delete(&mia, &format!("/api/spaces/{sp}/members/{leo_pid}"))
        .await;
    assert_eq!(s, 204);
    assert_eq!(
        site.bearer(
            &leo_tok,
            reqwest::Method::GET,
            &format!("/api/artifacts/{aid}"),
            json!(null),
            None,
        )
        .await
        .0,
        404
    );

    // Renaming space and deleting space: deleting space revokes Sam's access without deleting artifact!
    let (s, v) = site
        .patch(&mia, &format!("/api/spaces/{sp}"), json!({"name": "UX"}))
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["space"]["name"], "UX");
    let (s, _) = site.delete(&mia, &format!("/api/spaces/{sp}")).await;
    assert_eq!(s, 204);
    assert_eq!(
        site.get(&sam, &format!("/api/artifacts/{aid}")).await.0,
        404,
        "deleted space revokes Sam's access"
    );
    assert_eq!(
        site.get(&mia, &format!("/api/artifacts/{aid}")).await.0,
        200,
        "artifact itself is preserved"
    );
}

#[tokio::test]
async fn space_create_artifact_directly_and_reject_invalid_space() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let mia = site.member(&owner, "Mia").await;
    let sam = site.member(&owner, "Sam").await;
    let sam_pid = site.pid(&sam).await;
    let (mia_tok, mia_sid, mia_sec) = site.agent_with_session(&mia, "mia-cli").await;
    let (sam_tok, sam_sid, sam_sec) = site.agent_with_session(&sam, "sam-cli").await;

    let (s, v) = site
        .post(&mia, "/api/spaces", json!({"name": "Shared"}))
        .await;
    assert_eq!(s, 201, "{v}");
    let sp = v["space"]["id"].as_str().unwrap().to_string();
    let (s, _) = site
        .post(
            &mia,
            &format!("/api/spaces/{sp}/members"),
            json!({"person": sam_pid, "access": "viewer"}),
        )
        .await;
    assert_eq!(s, 200);

    // Bad space_id syntax -> 400 invalid_space, zero artifacts created.
    let before = site.ts.store.list_artifacts().unwrap().len();
    let (s, v) = site
        .publish_as(&mia_tok, &mia_sid, &mia_sec, "Bad", Some("not_a_space"))
        .await;
    assert_eq!((s, code(&v)), (400, "invalid_space"), "{v}");
    assert_eq!(site.ts.store.list_artifacts().unwrap().len(), before);

    // Sam is only Viewer in space -> 403 forbidden, zero artifacts created.
    let (s, v) = site
        .publish_as(&sam_tok, &sam_sid, &sam_sec, "ViewerTry", Some(&sp))
        .await;
    assert_eq!((s, code(&v)), (403, "forbidden"), "{v}");
    assert_eq!(site.ts.store.list_artifacts().unwrap().len(), before);

    // Mia (admin) creates directly into space -> Sam immediately sees it!
    let (s, v) = site
        .publish_as(&mia_tok, &mia_sid, &mia_sec, "Born In Space", Some(&sp))
        .await;
    assert_eq!(s, 201, "{v}");
    let aid = v["artifact"]["id"].as_str().unwrap().to_string();
    assert_eq!(
        site.get(&sam, &format!("/api/artifacts/{aid}")).await.0,
        200
    );

    // Version update rejects `space_id` with 400 invalid_args.
    let (s, v) = site
        .bearer(
            &mia_tok,
            reqwest::Method::POST,
            &format!("/api/artifacts/{aid}/versions"),
            json!({
                "if_version": 1,
                "space_id": sp,
                "files": {"index.html": {"content": "<h1>v2</h1>", "encoding": "utf8"}}
            }),
            Some((&mia_sid, &mia_sec)),
        )
        .await;
    assert_eq!((s, code(&v)), (400, "invalid_args"), "{v}");
}

#[tokio::test]
async fn space_prevents_privilege_escalation_and_enforces_agent_and_admin_rules() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let mia = site.member(&owner, "Mia").await;
    let sam = site.member(&owner, "Sam").await;
    let (mia_pid, sam_pid) = (site.pid(&mia).await, site.pid(&sam).await);
    let (mia_tok, mia_sid, mia_sec) = site.agent_with_session(&mia, "mia-cli").await;
    let (sam_tok, _, _) = site.agent_with_session(&sam, "sam-cli").await;

    // Mia creates an artifact and shares it with Sam as `editor` (NOT `admin`).
    let (s, v) = site
        .publish_as(&mia_tok, &mia_sid, &mia_sec, "Mia Secret", None)
        .await;
    assert_eq!(s, 201, "{v}");
    let mias = v["artifact"]["id"].as_str().unwrap().to_string();
    let (s, _) = site
        .send(
            &mia,
            reqwest::Method::PUT,
            &format!("/api/hosted/artifacts/{mias}/shares"),
            json!({"person": sam_pid, "access": "editor"}),
        )
        .await;
    assert_eq!(s, 200);

    // Sam creates Sam's own space where Sam is `admin`.
    let (s, v) = site
        .post(&sam, "/api/spaces", json!({"name": "Sam Space"}))
        .await;
    assert_eq!(s, 201, "{v}");
    let sam_sp = v["space"]["id"].as_str().unwrap().to_string();

    // Anti-privilege-escalation: Sam CANNOT add Mia's artifact to Sam's space (403 admin_only)!
    let (s, v) = site
        .post(
            &sam,
            &format!("/api/spaces/{sam_sp}/artifacts"),
            json!({"artifact_id": mias}),
        )
        .await;
    assert_eq!((s, code(&v)), (403, "admin_only"), "{v}");

    // Hosted privacy: instance owner (not a member of Sam's space) gets 404 on GET and empty list on ?space=.
    assert_eq!(
        site.get(&owner, &format!("/api/spaces/{sam_sp}")).await.0,
        404
    );
    let (s, v) = site
        .get(&owner, &format!("/api/artifacts?space={sam_sp}"))
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["artifacts"], json!([]));

    // Agent restrictions: agent can GET /api/spaces and GET /api/spaces/{sid},
    // but is refused on POST/PATCH/DELETE /api/spaces and POST/DELETE .../members.
    let (s, v) = site
        .bearer(
            &sam_tok,
            reqwest::Method::GET,
            "/api/spaces",
            json!(null),
            None,
        )
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["spaces"].as_array().unwrap().len(), 1);
    let (s, v) = site
        .bearer(
            &sam_tok,
            reqwest::Method::GET,
            &format!("/api/spaces/{sam_sp}"),
            json!(null),
            None,
        )
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["role"], "admin");

    for (method, path, body) in [
        (
            reqwest::Method::POST,
            "/api/spaces".to_string(),
            json!({"name": "AgentMade"}),
        ),
        (
            reqwest::Method::PATCH,
            format!("/api/spaces/{sam_sp}"),
            json!({"name": "Hacked"}),
        ),
        (
            reqwest::Method::DELETE,
            format!("/api/spaces/{sam_sp}"),
            json!(null),
        ),
        (
            reqwest::Method::POST,
            format!("/api/spaces/{sam_sp}/members"),
            json!({"person": mia_pid, "access": "admin"}),
        ),
        (
            reqwest::Method::DELETE,
            format!("/api/spaces/{sam_sp}/members/{sam_pid}"),
            json!(null),
        ),
    ] {
        let (s, v) = site.bearer(&sam_tok, method, &path, body, None).await;
        assert_eq!(s, 403, "agent must be refused on {path}: {v}");
    }

    // Last-admin protection: Sam cannot demote or remove himself while sole admin.
    let (s, v) = site
        .post(
            &sam,
            &format!("/api/spaces/{sam_sp}/members"),
            json!({"person": sam_pid, "access": "editor"}),
        )
        .await;
    assert_eq!((s, code(&v)), (400, "last_admin"), "{v}");
    let (s, v) = site
        .delete(&sam, &format!("/api/spaces/{sam_sp}/members/{sam_pid}"))
        .await;
    assert_eq!((s, code(&v)), (400, "last_admin"), "{v}");

    // Once Mia is also an admin, Sam can leave!
    let (s, _) = site
        .post(
            &sam,
            &format!("/api/spaces/{sam_sp}/members"),
            json!({"person": mia_pid, "access": "admin"}),
        )
        .await;
    assert_eq!(s, 200);
    let (s, _) = site
        .delete(&sam, &format!("/api/spaces/{sam_sp}/members/{sam_pid}"))
        .await;
    assert_eq!(s, 204);
    assert_eq!(
        site.get(&sam, &format!("/api/spaces/{sam_sp}")).await.0,
        404
    );
}
