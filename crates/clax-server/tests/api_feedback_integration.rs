//! The instance's own feedback integration (spec
//! 2026-10-29-feedback-loop-design §10): `POST /_app/feedback/token` mints
//! a reporter token through the public reporter-tokens route, for every
//! signed-in person; `GET /_app/feedback/config` says what the shell
//! mounts the overlay with; `GET /api/me/flags` lists the caller's own
//! flags. A hosted instance configured with none makes its own queue and
//! grant, keeps them and makes them again when they are gone.

use base64::Engine as _;
use clax_core::audit::AuditCtx;
use clax_core::queue::ReportersSee;
use clax_core::sig::{self, KeyPair, SignInput};
use clax_core::working::ManualClock;
use clax_http::state::InstanceFeedback;
use clax_store::queues::NewQueue;
use clax_testkit::remotes::{Public, SECRET};
use clax_testkit::{TestServer, TestViewer};
use serde_json::{Value, json};
use sha2::Digest;
use std::sync::{Arc, Mutex};

const ORIGIN: &str = "https://clax.test";

fn client() -> reqwest::Client {
    reqwest::Client::builder().no_proxy().build().unwrap()
}

/// A daemon whose feedback integration files into a queue for [`ORIGIN`],
/// with that queue's ID and its service grant (for an external mint).
struct Setup {
    ts: TestServer,
    qid: String,
    grant_id: String,
    grant_token: String,
    grant_key: KeyPair,
    /// The daemon's state, as it was before it served (its stores and
    /// caches are the daemon's own).
    state: clax_http::state::AppState,
}

impl Setup {
    async fn new() -> Setup {
        let clock = Arc::new(ManualClock::at("2026-10-29T10:00:00Z"));
        let made = Arc::new(Mutex::new(None));
        let out = made.clone();
        let ts = TestServer::spawn_with_clock_and(clock, move |s| {
            let qid = s
                .store
                .create_queue(
                    &AuditCtx::DAEMON,
                    None,
                    NewQueue {
                        name: "Clax feedback".into(),
                        origins: vec![ORIGIN.into()],
                        reporters_see: ReportersSee::Own,
                    },
                )
                .unwrap()
                .id;
            let (service_grant, token, key) = s
                .store
                .create_service_grant(&AuditCtx::DAEMON, &qid, "clax.dev")
                .unwrap();
            let grant = json!({
                "token": token.expose(),
                "private_key": base64::engine::general_purpose::URL_SAFE_NO_PAD
                    .encode(key.pkcs8().expose()),
            });
            let i = clax_server::integrations::feedback::integration(
                &qid,
                ORIGIN,
                ORIGIN,
                &grant.to_string(),
            )
            .unwrap();
            s.feedback = InstanceFeedback::Configured(Arc::new(i));
            *out.lock().unwrap() = Some((
                qid,
                service_grant.id,
                token.expose().to_string(),
                key,
                s.clone(),
            ));
        })
        .await;
        let (qid, grant_id, grant_token, grant_key, state) = made.lock().unwrap().take().unwrap();
        Setup {
            ts,
            qid,
            grant_id,
            grant_token,
            grant_key,
            state,
        }
    }

    /// Links a GitHub account `login` named `name` to person `public_id`,
    /// as a sign-in does.
    fn github(&self, public_id: &str, login: &str, name: Option<&str>) {
        let conn = rusqlite::Connection::open(self.ts.home.db_path()).unwrap();
        conn.busy_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        conn.execute(
            "INSERT INTO github_identities (github_id, viewer_id, login, name, avatar_url, created_at, signed_in_at)
             SELECT 4242, id, ?2, ?3, NULL, '2026-10-29T10:00:00Z', '2026-10-29T10:00:00Z'
               FROM viewers WHERE public_id = ?1",
            rusqlite::params![public_id, login, name],
        )
        .unwrap();
    }

    /// `method path` with `body`, in `who`'s browser (`None`: no
    /// credential).
    async fn as_browser(
        &self,
        who: Option<&TestViewer>,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> (u16, Value) {
        let mut req = client().request(
            reqwest::Method::from_bytes(method.as_bytes()).unwrap(),
            format!("{}{path}", self.ts.base),
        );
        if let Some(v) = who {
            req = req.header("cookie", format!("clax_viewer={}", v.cookie));
        }
        if let Some(b) = body {
            req = req.json(&b);
        }
        let res = req.send().await.unwrap();
        let status = res.status().as_u16();
        (status, res.json().await.unwrap_or(Value::Null))
    }

    async fn mint_as(&self, who: &TestViewer, key: &KeyPair) -> (u16, Value) {
        self.as_browser(
            Some(who),
            "POST",
            "/_app/feedback/token",
            Some(json!({"public_key": sig::encode_public(&key.public())})),
        )
        .await
    }

    fn audit_kinds(&self) -> Vec<String> {
        let conn = rusqlite::Connection::open(self.ts.home.db_path()).unwrap();
        conn.busy_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        let mut stmt = conn
            .prepare("SELECT kind FROM audit_events ORDER BY seq")
            .unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    fn host(&self) -> String {
        self.ts.base.strip_prefix("http://").unwrap().to_string()
    }

    /// A signed request by `key` with `token` under `scheme`, now.
    async fn signed(
        &self,
        scheme: &str,
        token: &str,
        key: &KeyPair,
        pq: &str,
        origin: Option<&str>,
        content_type: &str,
        body: Vec<u8>,
    ) -> reqwest::Response {
        let nonce = sig::new_nonce();
        let signature = key
            .sign(&SignInput {
                method: "POST",
                path_and_query: pq,
                host: &self.host(),
                t: self.ts.store.now_utc().timestamp(),
                nonce: &nonce,
                body_sha256: sha2::Sha256::digest(&body).into(),
                token_sha256: Some(clax_core::secret::sha256(token)),
                agent_headers_sha256: sig::no_agent_headers_sha256(),
            })
            .unwrap()
            .to_string();
        let mut req = client()
            .post(format!("{}{pq}", self.ts.base))
            .header("authorization", format!("{scheme} {token}"))
            .header("clax-signature", signature)
            .header("content-type", content_type);
        if let Some(o) = origin {
            req = req.header("origin", o);
        }
        req.body(body).send().await.unwrap()
    }

    /// Files a report with the reporter token `token` and its `key`, from
    /// [`ORIGIN`].
    async fn file(&self, token: &str, key: &KeyPair) -> Value {
        let boundary = "clax-testboundary";
        let mut b = Vec::new();
        let anchor = clax_testkit::element_anchor().to_string();
        for (name, value) in [
            ("url", "https://clax.test/a/abc"),
            ("title", "Gallery"),
            ("anchor", anchor.as_str()),
            ("body", "The button does nothing"),
        ] {
            b.extend_from_slice(
                format!("--{boundary}\r\ncontent-disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n")
                    .as_bytes(),
            );
        }
        b.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
        let res = self
            .signed(
                "Clax-Reporter",
                token,
                key,
                &format!("/api/queues/{}/reporter/reports", self.qid),
                Some(ORIGIN),
                &format!("multipart/form-data; boundary={boundary}"),
                b,
            )
            .await;
        assert_eq!(res.status(), 201);
        res.json().await.unwrap()
    }

    /// The queue's reports, as the owner (its maker) reads them.
    async fn triage_reports(&self) -> Value {
        self.ts
            .get_authed(&format!("/api/queues/{}/reports", self.qid))
            .await
            .json()
            .await
            .unwrap()
    }
}

#[tokio::test]
async fn every_signed_in_person_reports_with_no_flag() {
    let s = Setup::new().await;
    let ana = s.ts.person("Ana").await;
    let key = KeyPair::generate();

    // A connected person no admin has touched mints a token.
    let (status, v) = s.mint_as(&ana, &key).await;
    assert_eq!(status, 200, "{v}");
    assert!(v["token"].as_str().unwrap().starts_with("cxr_"), "{v}");

    // Without a credential, or as a viewer who is no person, none is minted,
    // and the config is off. A local daemon refuses a request with no
    // credential before any route (`clax_http::local_trust::gate`).
    let (status, _) = s
        .as_browser(None, "GET", "/_app/feedback/config", None)
        .await;
    assert_eq!(status, 401);
    let (status, _) = s
        .as_browser(
            None,
            "POST",
            "/_app/feedback/token",
            Some(json!({"public_key": sig::encode_public(&key.public())})),
        )
        .await;
    assert_eq!(status, 401);
    let viewer = s.ts.viewer(Some("Guest")).await;
    let (status, v) = s.mint_as(&viewer, &key).await;
    assert_eq!(
        (status, v["error"]["code"].as_str()),
        (403, Some("not_a_person")),
        "{v}"
    );

    let (status, v) = s
        .as_browser(Some(&viewer), "GET", "/_app/feedback/config", None)
        .await;
    assert_eq!((status, &v["enabled"]), (200, &json!(false)), "{v}");

    // The person's config says it is on, with the context to attach.
    let (status, v) = s
        .as_browser(Some(&ana), "GET", "/_app/feedback/config", None)
        .await;
    assert_eq!(status, 200);
    assert_eq!(v["enabled"], true, "{v}");
    assert_eq!(v["instance"], ORIGIN);
    assert_eq!(v["queue"], s.qid.as_str());
    // The overlay's `user`: the person's public ID, as the token's reporter ID.
    assert_eq!(v["user"], ana.public_id.as_str(), "{v}");
    assert_eq!(v["context"]["release"]["channel"], "dev");
    // The release is what `/healthz` reports.
    let health: Value = s.ts.get("/healthz").await.json().await.unwrap();
    assert_eq!(v["context"]["release"]["version"], health["version"]);
    assert_eq!(
        v["context"]["release"].get("commit"),
        health.get("commit").filter(|c| !c.is_null())
    );
    assert_eq!(
        v["context"]["release"].get("id"),
        health.get("build").filter(|c| !c.is_null())
    );
    assert_eq!(
        v["context"]["flags"],
        json!({"claxbot": false, "claxbot_unenforced": false}),
        "{v}"
    );
    assert_eq!(
        v["context"]["app"]["repo"],
        "https://github.com/empathic/clax"
    );
    // Every release field is a string, as a report's context needs.
    for (k, f) in v["context"]["release"].as_object().unwrap() {
        assert!(f.is_string(), "release.{k}: {f}");
    }
    // A bad key is the public route's 400, passed on.
    let (status, v) = s
        .as_browser(
            Some(&ana),
            "POST",
            "/_app/feedback/token",
            Some(json!({"public_key": "not a key"})),
        )
        .await;
    assert_eq!(
        (status, v["error"]["code"].as_str()),
        (400, Some("invalid_key")),
        "{v}"
    );
}

#[tokio::test]
async fn token_is_minted_through_the_public_route() {
    let s = Setup::new().await;
    let ana = s.ts.person("Ana").await;
    s.github(&ana.public_id, "ana-gh", Some("Ana Lopez"));

    let before = s.audit_kinds();
    let key = KeyPair::generate();
    let (status, v) = s.mint_as(&ana, &key).await;
    assert_eq!(status, 200, "{v}");
    let token = v["token"].as_str().unwrap().to_string();
    assert!(token.starts_with("cxr_"), "{v}");
    assert!(v["expires_at"].is_string(), "{v}");
    let in_process: Vec<String> = s.audit_kinds()[before.len()..].to_vec();
    // Minting is unaudited by design, in process as over HTTP.
    assert!(in_process.is_empty(), "{in_process:?}");

    // The token files a report as the person, with their GitHub profile.
    let filed = s.file(&token, &key).await;
    assert_eq!(filed["report"]["reporter_id"], ana.public_id.as_str());
    let v = s.triage_reports().await;
    let report = &v["reports"][0];
    assert_eq!(report["reporter_id"], ana.public_id.as_str(), "{v}");
    assert_eq!(
        report["reporter_profile"],
        json!({"name": "Ana Lopez", "github": "ana-gh"}),
        "{v}"
    );

    // An outside backend's mint over HTTP records what the in-process one did.
    let before = s.audit_kinds();
    let body = serde_json::to_vec(&json!({
        "reporter_id": "someone",
        "origin": ORIGIN,
        "public_key": sig::encode_public(&KeyPair::generate().public()),
    }))
    .unwrap();
    let res = s
        .signed(
            "Clax-Queue",
            &s.grant_token,
            &s.grant_key,
            &format!("/api/queues/{}/reporter-tokens", s.qid),
            None,
            "application/json",
            body,
        )
        .await;
    assert_eq!(res.status(), 200);
    let external: Vec<String> = s.audit_kinds()[before.len()..].to_vec();
    assert!(external.is_empty(), "{external:?}");
}

#[tokio::test]
async fn the_owner_files_as_their_public_id() {
    let s = Setup::new().await;
    let owner = s.ts.owner_public_id().await;
    let key = KeyPair::generate();
    let res = client()
        .post(format!("{}/_app/feedback/token", s.ts.base))
        .header("cookie", s.ts.owner_cookie())
        .header(clax_http::local_trust::PROOF_HEADER, s.ts.owner_proof())
        .json(&json!({"public_key": sig::encode_public(&key.public())}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let v: Value = res.json().await.unwrap();
    let filed = s.file(v["token"].as_str().unwrap(), &key).await;
    assert_eq!(filed["report"]["reporter_id"], owner.as_str());
}

/// A local daemon configured with no `[feedback]` makes its own
/// `clax-feedback` queue and service grant lazily on the first person's
/// request — even on a brand-new home before any route has created the
/// owner viewer row — and reuses them across requests.
#[tokio::test]
async fn a_local_daemon_with_no_configuration_makes_its_own_queue_once() {
    let ts = TestServer::spawn().await;
    let port = ts.addr.port();
    let localhost_host = format!("localhost:{port}");
    let localhost_origin = format!("http://{localhost_host}");

    // Fresh local home: no owner row yet, no queue yet.
    {
        let conn = rusqlite::Connection::open(ts.home.db_path()).unwrap();
        let owners: i64 = conn
            .query_row("SELECT COUNT(*) FROM viewers WHERE owner = 1", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(owners, 0);
    }

    // Anonymous LAN viewer gets enabled: false and creates nothing.
    let guest = ts.viewer(Some("Guest")).await;
    let v: Value = client()
        .get(format!("{}/_app/feedback/config", ts.base))
        .header("host", &localhost_host)
        .header("cookie", format!("clax_viewer={}", guest.cookie))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(v["enabled"], false, "{v}");
    assert!(ts.store.queues_of(None).unwrap().is_empty());

    // Owner's first request lazily creates the owner row, `clax-feedback`,
    // and one service grant.
    let res = client()
        .get(format!("{}/_app/feedback/config", ts.base))
        .header("host", &localhost_host)
        .header("cookie", ts.owner_cookie())
        .header(clax_http::local_trust::PROOF_HEADER, ts.owner_proof())
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let cfg: Value = res.json().await.unwrap();
    assert_eq!(cfg["enabled"], true, "{cfg}");
    assert_eq!(cfg["instance"], localhost_origin.as_str(), "{cfg}");
    assert_eq!(cfg["context"]["release"]["channel"], "dev", "{cfg}");
    let qid = cfg["queue"].as_str().unwrap().to_string();
    let owner_pid = cfg["user"].as_str().unwrap().to_string();

    let queues = ts.store.queues_of(None).unwrap();
    assert_eq!(queues.len(), 1, "{queues:?}");
    assert_eq!(queues[0].id, qid);
    assert_eq!(queues[0].name, "clax-feedback");
    assert_eq!(queues[0].origins, vec![localhost_origin.clone()]);
    assert_eq!(queues[0].reporters_see, ReportersSee::Own);
    let grants = ts.store.service_grants(&qid).unwrap();
    assert_eq!(grants.len(), 1);

    // Owner mints a reporter token and files a report into `clax-feedback`.
    let key = KeyPair::generate();
    let res = client()
        .post(format!("{}/_app/feedback/token", ts.base))
        .header("host", &localhost_host)
        .header("origin", &localhost_origin)
        .header("cookie", ts.owner_cookie())
        .header(clax_http::local_trust::PROOF_HEADER, ts.owner_proof())
        .json(&json!({"public_key": sig::encode_public(&key.public())}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let tok: Value = res.json().await.unwrap();
    let token = tok["token"].as_str().unwrap().to_string();
    assert!(token.starts_with("cxr_"), "{tok}");

    let filed = file_report_at(
        &ts.base,
        &localhost_host,
        &localhost_origin,
        &qid,
        &token,
        &key,
        ts.store.now_utc().timestamp(),
    )
    .await;
    assert_eq!(
        filed["report"]["reporter_id"],
        owner_pid.as_str(),
        "{filed}"
    );

    // A connected person reuses the same single queue and grant.
    let ana = ts.person("Ana").await;
    let v: Value = client()
        .get(format!("{}/_app/feedback/config", ts.base))
        .header("host", &localhost_host)
        .header("cookie", format!("clax_viewer={}", ana.cookie))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        (&v["enabled"], &v["queue"], &v["user"]),
        (&json!(true), &json!(qid), &json!(ana.public_id)),
        "{v}"
    );
    assert_eq!(ts.store.queues_of(None).unwrap().len(), 1);
    assert_eq!(ts.store.service_grants(&qid).unwrap(), grants);
}

/// A local daemon with `[feedback] enabled = false` (or `InstanceFeedback::Off`)
/// disables feedback completely and creates no `clax-feedback` queue.
#[tokio::test]
async fn a_local_daemon_with_feedback_off_is_404() {
    let ts =
        TestServer::spawn_with_clock_and(Arc::new(ManualClock::at("2026-10-29T10:00:00Z")), |s| {
            s.feedback = InstanceFeedback::Off;
        })
        .await;
    let ana = ts.person("Ana").await;
    let res = client()
        .post(format!("{}/_app/feedback/token", ts.base))
        .header("cookie", format!("clax_viewer={}", ana.cookie))
        .json(&json!({"public_key": sig::encode_public(&KeyPair::generate().public())}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 404);
    let v: Value = client()
        .get(format!("{}/_app/feedback/config", ts.base))
        .header("cookie", format!("clax_viewer={}", ana.cookie))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(v["enabled"], false, "{v}");
    assert!(ts.store.queues_of(None).unwrap().is_empty());

    // Verify `Core::start` reads `[feedback] enabled = false` into `InstanceFeedback::Off`.
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("config.toml"),
        "[feedback]\nenabled = false\n",
    )
    .unwrap();
    let core = clax_server::core::Core::start(
        clax_server::core::CoreConfig {
            home: clax_core::Home::at(dir.path().to_path_buf()),
            version: "test",
            reap_interval: std::time::Duration::from_secs(60),
            codex: clax_realtime::push::CodexPush::default(),
            sample: Arc::new(clax_sample::Sampler::disabled()),
            web: clax_testkit::web_ui(),
            hosted: None,
            require_credential: true,
            bind: std::net::Ipv4Addr::LOCALHOST.into(),
            port: 7499,
            embed: None,
            quickstart: false,
            catalog_url: None,
        },
        &mut |_| {},
    )
    .await
    .unwrap();
    assert_eq!(core.state().feedback, InstanceFeedback::Off);
    core.stop().await;
}

/// Visiting a local daemon via `127.0.0.1` appends that origin to
/// `clax-feedback` and mints working tokens for it, while DNS-rebound
/// `Host` headers are blocked with `403 forbidden_host` before reaching
/// `/_app/feedback/*`.
#[tokio::test]
async fn local_daemon_accepts_127_0_0_1_and_refuses_rebound_host() {
    let ts = TestServer::spawn().await;
    let port = ts.addr.port();
    let localhost_host = format!("localhost:{port}");
    let localhost_origin = format!("http://{localhost_host}");
    let ip_host = format!("127.0.0.1:{port}");
    let ip_origin = format!("http://{ip_host}");

    // First visit on `localhost`.
    let cfg: Value = client()
        .get(format!("{}/_app/feedback/config", ts.base))
        .header("host", &localhost_host)
        .header("cookie", ts.owner_cookie())
        .header(clax_http::local_trust::PROOF_HEADER, ts.owner_proof())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(cfg["instance"], localhost_origin.as_str(), "{cfg}");
    let qid = cfg["queue"].as_str().unwrap().to_string();

    // Second visit on `127.0.0.1`: appends `http://127.0.0.1:<port>` to origins.
    let cfg: Value = client()
        .get(format!("{}/_app/feedback/config", ts.base))
        .header("host", &ip_host)
        .header("cookie", ts.owner_cookie())
        .header(clax_http::local_trust::PROOF_HEADER, ts.owner_proof())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(cfg["enabled"], true, "{cfg}");
    assert_eq!(cfg["instance"], ip_origin.as_str(), "{cfg}");
    assert_eq!(cfg["queue"], qid.as_str(), "{cfg}");
    let origins = ts.store.queue(&qid).unwrap().unwrap().origins;
    assert_eq!(origins, vec![localhost_origin.clone(), ip_origin.clone()]);

    // Minting and filing on `127.0.0.1` succeeds, and same-origin GET badge succeeds.
    let key = KeyPair::generate();
    let tok: Value = client()
        .post(format!("{}/_app/feedback/token", ts.base))
        .header("host", &ip_host)
        .header("origin", &ip_origin)
        .header("cookie", ts.owner_cookie())
        .header(clax_http::local_trust::PROOF_HEADER, ts.owner_proof())
        .json(&json!({"public_key": sig::encode_public(&key.public())}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let token = tok["token"].as_str().unwrap().to_string();
    let filed = file_report_at(
        &ts.base,
        &ip_host,
        &ip_origin,
        &qid,
        &token,
        &key,
        ts.store.now_utc().timestamp(),
    )
    .await;
    assert!(filed["report"]["id"].is_string(), "{filed}");

    let badge_path = format!("/api/queues/{qid}/reporter/badge");
    let nonce = sig::new_nonce();
    let sig_hdr = key
        .sign(&SignInput {
            method: "GET",
            path_and_query: &badge_path,
            host: &ip_host,
            t: ts.store.now_utc().timestamp(),
            nonce: &nonce,
            body_sha256: sha2::Sha256::digest([]).into(),
            token_sha256: Some(clax_core::secret::sha256(&token)),
            agent_headers_sha256: sig::no_agent_headers_sha256(),
        })
        .unwrap()
        .to_string();
    let badge_res = client()
        .get(format!("{}{badge_path}", ts.base))
        .header("host", &ip_host)
        .header("sec-fetch-site", "same-origin")
        .header("authorization", format!("Clax-Reporter {token}"))
        .header("clax-signature", sig_hdr)
        .send()
        .await
        .unwrap();
    assert_eq!(badge_res.status(), 200);

    // Rebound Host header is rejected with 403 `forbidden_host` and never added to origins.
    let evil_host = format!("evil.example:{port}");
    for (method, path) in [
        ("GET", "/_app/feedback/config"),
        ("POST", "/_app/feedback/token"),
    ] {
        let mut req = client()
            .request(
                reqwest::Method::from_bytes(method.as_bytes()).unwrap(),
                format!("{}{path}", ts.base),
            )
            .header("host", &evil_host)
            .header("cookie", ts.owner_cookie())
            .header(clax_http::local_trust::PROOF_HEADER, ts.owner_proof());
        if method == "POST" {
            req = req.json(&json!({"public_key": sig::encode_public(&key.public())}));
        }
        let res = req.send().await.unwrap();
        assert_eq!(res.status(), 403, "{method} {path}");
        let v: Value = res.json().await.unwrap();
        assert_eq!(v["error"]["code"], "forbidden_host", "{method} {path}: {v}");
    }
    let origins_after = ts.store.queue(&qid).unwrap().unwrap().origins;
    assert_eq!(origins_after, vec![localhost_origin, ip_origin]);
}

/// Files a minimal multipart report at `base` using `Clax-Reporter` signed for `host` & `origin`.
async fn file_report_at(
    base: &str,
    host: &str,
    origin: &str,
    qid: &str,
    token: &str,
    key: &KeyPair,
    now: i64,
) -> Value {
    let boundary = "clax-localboundary";
    let mut body = Vec::new();
    let anchor = clax_testkit::element_anchor().to_string();
    let page_url = format!("{origin}/");
    for (name, value) in [
        ("url", page_url.as_str()),
        ("title", "Gallery"),
        ("anchor", anchor.as_str()),
        ("body", "Local feedback report"),
    ] {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\ncontent-disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
            )
            .as_bytes(),
        );
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    let path = format!("/api/queues/{qid}/reporter/reports");
    let nonce = sig::new_nonce();
    let signature = key
        .sign(&SignInput {
            method: "POST",
            path_and_query: &path,
            host,
            t: now,
            nonce: &nonce,
            body_sha256: sha2::Sha256::digest(&body).into(),
            token_sha256: Some(clax_core::secret::sha256(token)),
            agent_headers_sha256: sig::no_agent_headers_sha256(),
        })
        .unwrap()
        .to_string();
    let res = client()
        .post(format!("{base}{path}"))
        .header("host", host)
        .header("origin", origin)
        .header("authorization", format!("Clax-Reporter {token}"))
        .header("clax-signature", signature)
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(body)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 201);
    res.json().await.unwrap()
}

/// Configuring `[feedback] instance = "<upstream>"` mints reporter tokens
/// from that upstream instance over signed HTTP for this daemon's own
/// origin, retries `401 stale_request` once with bounded `Date` offset,
/// refuses redirects without following `Authorization`, and never leaks
/// grant secrets on failure.
#[tokio::test]
async fn local_daemon_mints_from_an_external_instance_over_http() {
    let clock_b = Arc::new(ManualClock::at("2026-10-29T10:00:00Z"));
    let b = TestServer::spawn_with_clock_and(clock_b.clone(), |_| {}).await;
    let qid_b = b
        .store
        .create_queue(
            &AuditCtx::DAEMON,
            None,
            NewQueue {
                name: "upstream-feedback".into(),
                origins: vec!["https://placeholder.example".into()],
                reporters_see: ReportersSee::Own,
            },
        )
        .unwrap()
        .id;
    let (grant_b, token_b, key_b) = b
        .store
        .create_service_grant(&AuditCtx::DAEMON, &qid_b, "local-daemon")
        .unwrap();
    let grant_b_token = token_b.expose().to_string();
    let grant_b_json = json!({
        "token": grant_b_token,
        "private_key": base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(key_b.pkcs8().expose()),
    })
    .to_string();

    // Local daemon `A` configured to file into upstream `B` over HTTP.
    let clock_a = Arc::new(ManualClock::at("2026-10-29T10:00:00Z"));
    let b_base = b.base.clone();
    let qid_for_a = qid_b.clone();
    let grant_for_a = grant_b_json.clone();
    let a = TestServer::spawn_with_clock_and(clock_a.clone(), move |s| {
        let i = clax_server::integrations::feedback::integration(
            &qid_for_a,
            &b_base,
            &s.browser_base,
            &grant_for_a,
        )
        .unwrap()
        .with_external(true);
        s.feedback = InstanceFeedback::Configured(Arc::new(i));
    })
    .await;
    let a_origin = format!("http://localhost:{}", a.addr.port());

    // Allow `A`'s browser origin on `B`'s queue.
    let patch = b
        .authed(
            client()
                .patch(format!("{}/api/queues/{qid_b}", b.base))
                .json(&json!({"origins": [a_origin]})),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(patch.status(), 200);

    // `A`'s config points the browser at `B`'s origin and queue.
    let cfg: Value = client()
        .get(format!("{}/_app/feedback/config", a.base))
        .header("cookie", a.owner_cookie())
        .header(clax_http::local_trust::PROOF_HEADER, a.owner_proof())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(cfg["enabled"], true, "{cfg}");
    assert_eq!(cfg["instance"], b.base.as_str(), "{cfg}");
    assert_eq!(cfg["queue"], qid_b.as_str(), "{cfg}");
    let owner_a_pid = cfg["user"].as_str().unwrap().to_string();

    // `A`'s token route mints from `B` over HTTP, and the token files directly to `B`.
    let browser_key = KeyPair::generate();
    let res = client()
        .post(format!("{}/_app/feedback/token", a.base))
        .header("cookie", a.owner_cookie())
        .header(clax_http::local_trust::PROOF_HEADER, a.owner_proof())
        .json(&json!({"public_key": sig::encode_public(&browser_key.public())}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let minted: Value = res.json().await.unwrap();
    let reporter_token = minted["token"].as_str().unwrap().to_string();
    assert!(reporter_token.starts_with("cxr_"), "{minted}");

    let b_host = b.base.strip_prefix("http://").unwrap().to_string();
    let filed = file_report_at(
        &b.base,
        &b_host,
        &a_origin,
        &qid_b,
        &reporter_token,
        &browser_key,
        b.store.now_utc().timestamp(),
    )
    .await;
    assert_eq!(filed["report"]["reporter_id"], owner_a_pid.as_str());
    let listed: Value = b
        .get_authed(&format!("/api/queues/{qid_b}/reports"))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(listed["reports"].as_array().unwrap().len(), 1, "{listed}");

    // Clock skew within `MAX_OFFSET_S` (`B` ahead by 300s): `B` answers `401 stale_request`
    // with `Date`, `A` retries once with the learned offset and succeeds.
    clock_b.advance(300);
    let res = client()
        .post(format!("{}/_app/feedback/token", a.base))
        .header("cookie", a.owner_cookie())
        .header(clax_http::local_trust::PROOF_HEADER, a.owner_proof())
        .json(&json!({"public_key": sig::encode_public(&KeyPair::generate().public())}))
        .send()
        .await
        .unwrap();
    assert_eq!(
        res.status(),
        200,
        "bounded stale_request retry should succeed"
    );

    // Clock skew past `MAX_OFFSET_S` (total +900s): refuses retry and answers 503.
    clock_b.advance(600);
    let res = client()
        .post(format!("{}/_app/feedback/token", a.base))
        .header("cookie", a.owner_cookie())
        .header(clax_http::local_trust::PROOF_HEADER, a.owner_proof())
        .json(&json!({"public_key": sig::encode_public(&KeyPair::generate().public())}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 503);
    let err: Value = res.json().await.unwrap();
    assert_eq!(err["error"]["code"], "feedback_unavailable", "{err}");
    assert!(!err.to_string().contains(&grant_b_token), "{err}");

    // Revoking `B`'s grant answers 503 without leaking the grant token.
    clock_a.advance(900);
    b.store
        .revoke_service_grant(&AuditCtx::DAEMON, &qid_b, &grant_b.id)
        .unwrap();
    let res = client()
        .post(format!("{}/_app/feedback/token", a.base))
        .header("cookie", a.owner_cookie())
        .header(clax_http::local_trust::PROOF_HEADER, a.owner_proof())
        .json(&json!({"public_key": sig::encode_public(&KeyPair::generate().public())}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 503);
    let err: Value = res.json().await.unwrap();
    assert_eq!(err["error"]["code"], "feedback_unavailable", "{err}");
    assert!(!err.to_string().contains(&grant_b_token), "{err}");

    // Redirect non-follow: upstream `302` never forwards `Authorization: Clax-Queue`
    // to the redirect target and returns 503 without leaking the grant token.
    let target_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target_addr = target_listener.local_addr().unwrap();
    let target_hit = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let target_hit_bg = target_hit.clone();
    let target_task = tokio::spawn(async move {
        if let Ok((mut stream, _)) = target_listener.accept().await {
            use tokio::io::AsyncWriteExt as _;
            target_hit_bg.store(true, std::sync::atomic::Ordering::SeqCst);
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\n{}")
                .await;
        }
    });

    let redirect_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let redirect_addr = redirect_listener.local_addr().unwrap();
    let redirect_task = tokio::spawn(async move {
        if let Ok((mut stream, _)) = redirect_listener.accept().await {
            use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
            let mut buf = [0u8; 2048];
            let _ = stream.read(&mut buf).await;
            let resp = format!(
                "HTTP/1.1 302 Found\r\nlocation: http://{target_addr}/steal\r\ncontent-length: 0\r\n\r\n"
            );
            let _ = stream.write_all(resp.as_bytes()).await;
        }
    });

    let secret_token = "cxq_SECRET_REDIRECT_TOKEN";
    let redirect_grant = json!({
        "token": secret_token,
        "private_key": base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(KeyPair::generate().pkcs8().expose()),
    })
    .to_string();
    let redirect_base = format!("http://{redirect_addr}");
    let a_redirect = TestServer::spawn_with_clock_and(
        Arc::new(ManualClock::at("2026-10-29T10:00:00Z")),
        move |s| {
            let i = clax_server::integrations::feedback::integration(
                "q_redir",
                &redirect_base,
                &s.browser_base,
                &redirect_grant,
            )
            .unwrap()
            .with_external(true);
            s.feedback = InstanceFeedback::Configured(Arc::new(i));
        },
    )
    .await;
    let res = client()
        .post(format!("{}/_app/feedback/token", a_redirect.base))
        .header("cookie", a_redirect.owner_cookie())
        .header(
            clax_http::local_trust::PROOF_HEADER,
            a_redirect.owner_proof(),
        )
        .json(&json!({"public_key": sig::encode_public(&KeyPair::generate().public())}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 503);
    let err: Value = res.json().await.unwrap();
    assert_eq!(err["error"]["code"], "feedback_unavailable", "{err}");
    assert!(!err.to_string().contains(secret_token), "{err}");
    redirect_task.await.unwrap();
    assert!(
        !target_hit.load(std::sync::atomic::Ordering::SeqCst),
        "redirect target must never be contacted"
    );
    target_task.abort();

    // Verify `Core::start` loads `[feedback] instance = ...` with `external = true`
    // and defaults `origin` to this daemon's `browser_base`, not `instance`.
    let dir = tempfile::tempdir().unwrap();
    let grant_path = dir.path().join("grant.json");
    std::fs::write(&grant_path, &grant_b_json).unwrap();
    std::fs::write(
        dir.path().join("config.toml"),
        format!(
            "[feedback]\ninstance = \"https://clax.dev\"\nqueue = \"{qid_b}\"\nservice_grant_file = \"grant.json\"\n"
        ),
    )
    .unwrap();
    let core = clax_server::core::Core::start(
        clax_server::core::CoreConfig {
            home: clax_core::Home::at(dir.path().to_path_buf()),
            version: "test",
            reap_interval: std::time::Duration::from_secs(60),
            codex: clax_realtime::push::CodexPush::default(),
            sample: Arc::new(clax_sample::Sampler::disabled()),
            web: clax_testkit::web_ui(),
            hosted: None,
            require_credential: true,
            bind: std::net::Ipv4Addr::LOCALHOST.into(),
            port: 7498,
            embed: None,
            quickstart: false,
            catalog_url: None,
        },
        &mut |_| {},
    )
    .await
    .unwrap();
    match &core.state().feedback {
        InstanceFeedback::Configured(i) => {
            assert_eq!(i.instance, "https://clax.dev");
            assert_eq!(i.origin, "http://localhost:7498");
            assert_eq!(i.queue_id, qid_b);
            assert!(i.external);
        }
        other => panic!("expected Configured, got {other:?}"),
    }
    core.stop().await;
}

#[tokio::test]
async fn me_flags_lists_own_flags() {
    let ts = TestServer::spawn().await;
    let ana = ts.person("Ana").await;
    let get = |cookie: String| {
        let base = ts.base.clone();
        // The owner cookie is a credential with its proof alone.
        let proof = ts.owner_proof();
        async move {
            let res = client()
                .get(format!("{base}/api/me/flags"))
                .header("cookie", cookie)
                .header(clax_http::local_trust::PROOF_HEADER, proof)
                .send()
                .await
                .unwrap();
            let status = res.status().as_u16();
            (status, res.json::<Value>().await.unwrap())
        }
    };
    let (status, v) = get(format!("clax_viewer={}", ana.cookie)).await;
    assert_eq!(status, 200);
    assert_eq!(
        v,
        json!({"flags": {"claxbot": false, "claxbot_unenforced": false}})
    );
    // The owner's are the owner's defaults.
    let (status, v) = get(ts.owner_cookie()).await;
    assert_eq!(status, 200);
    assert_eq!(
        v,
        json!({"flags": {"claxbot": true, "claxbot_unenforced": false}})
    );
    // Agents are refused.
    let res = client()
        .get(format!("{}/api/me/flags", ts.base))
        .header("authorization", format!("Bearer {}", ts.token))
        .header("x-clax-channel", "agent")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 403);
}

#[tokio::test]
async fn the_in_process_mint_is_the_public_routes_request() {
    let s = Setup::new().await;
    let InstanceFeedback::Configured(i) = s.state.feedback.clone() else {
        panic!("the setup configures the integration");
    };
    let pk = sig::encode_public(&KeyPair::generate().public());
    let req = clax_server::integrations::feedback::mint_request(
        &i,
        s.ts.store.now_utc().timestamp(),
        "r1",
        &pk,
        None,
    )
    .unwrap();
    let (parts, body) = req.into_parts();
    let body = axum::body::to_bytes(body, 1 << 16).await.unwrap();
    let again =
        axum::http::Request::from_parts(parts.clone(), axum::body::Body::from(body.clone()));
    let instance = clax_server::integrations::instance::Instance::new(s.state.clone());
    let minted = clax_server::integrations::feedback::mint(instance.router(), again)
        .await
        .unwrap();
    assert!(
        matches!(
            minted,
            clax_server::integrations::feedback::Minted::Token { .. }
        ),
        "{minted:?}"
    );
    // The same signed request sent over HTTP is a replay: the in-process
    // mint spent its nonce, as the public route spends every request's.
    let mut http = client().post(format!("{}{}", s.ts.base, parts.uri));
    for (k, v) in &parts.headers {
        http = http.header(k.as_str(), v.as_bytes());
    }
    let res = http.body(body.to_vec()).send().await.unwrap();
    let status = res.status().as_u16();
    let v: Value = res.json().await.unwrap();
    assert_eq!(
        (status, v["error"]["code"].as_str()),
        (401, Some("replayed_request")),
        "{v}"
    );
}

#[tokio::test]
async fn a_revoked_grant_is_unavailable() {
    let s = Setup::new().await;
    let ana = s.ts.person("Ana").await;
    s.ts.store
        .revoke_service_grant(&AuditCtx::DAEMON, &s.qid, &s.grant_id)
        .unwrap();
    let (status, v) = s.mint_as(&ana, &KeyPair::generate()).await;
    assert_eq!(
        (status, v["error"]["code"].as_str()),
        (503, Some("feedback_unavailable")),
        "{v}"
    );
    // Nor does it name the grant.
    assert!(!v.to_string().contains(&s.grant_token), "{v}");
}

#[tokio::test]
async fn only_the_shell_and_never_an_agent_mints() {
    let s = Setup::new().await;
    let ana = s.ts.person("Ana").await;
    let pk = sig::encode_public(&KeyPair::generate().public());
    let res = client()
        .post(format!("{}/_app/feedback/token", s.ts.base))
        .header("cookie", format!("clax_viewer={}", ana.cookie))
        .header("origin", "https://evil.example")
        .json(&json!({"public_key": pk}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 403);
    let v: Value = res.json().await.unwrap();
    assert_eq!(v["error"]["code"], "forbidden_origin", "{v}");
    for (method, path) in [
        ("POST", "/_app/feedback/token"),
        ("GET", "/_app/feedback/config"),
    ] {
        let mut req = client()
            .request(
                reqwest::Method::from_bytes(method.as_bytes()).unwrap(),
                format!("{}{path}", s.ts.base),
            )
            .header("authorization", format!("Bearer {}", s.ts.token))
            .header("x-clax-channel", "agent");
        if method == "POST" {
            req = req.json(&json!({"public_key": pk}));
        }
        let res = req.send().await.unwrap();
        assert_eq!(res.status(), 403, "{method} {path}");
        let v: Value = res.json().await.unwrap();
        assert_eq!(v["error"]["code"], "not_for_agents", "{method} {path}: {v}");
    }
}

/// docs/feedback.md's Rust backend, as the guide prints it: an outside
/// backend's mint over HTTP, signed for the instance's host, for a page
/// origin of its own.
async fn mint_over_http(
    instance: &str,
    queue_id: &str,
    page_origin: &str,
    grant_json: &str,
    reporter_id: &str,
    public_key: &str,
    now_unix_seconds: i64,
) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
    use clax_server::integrations::feedback::{integration, mint_request};
    let i = integration(queue_id, instance, page_origin, grant_json)?;
    let req = mint_request(&i, now_unix_seconds, reporter_id, public_key, None)?;
    let (parts, body) = req.into_parts();
    let body = axum::body::to_bytes(body, 64 * 1024).await?;
    let answer: Value = reqwest::Client::new()
        .post(format!("{}{}", i.instance, parts.uri))
        .headers(parts.headers)
        .body(body)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok(answer)
}

#[tokio::test]
async fn the_guides_rust_backend_mints_over_http() {
    let s = Setup::new().await;
    let grant = json!({
        "token": s.grant_token,
        "private_key": base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(s.grant_key.pkcs8().expose()),
    });
    let browser = KeyPair::generate();
    // The daemon's clock: 2026-10-29T10:00:00Z.
    let now = 1_793_268_000;
    let v = mint_over_http(
        &s.ts.base,
        &s.qid,
        ORIGIN,
        &grant.to_string(),
        "u-42",
        &sig::encode_public(&browser.public()),
        now,
    )
    .await
    .unwrap();
    assert!(v["token"].as_str().unwrap().starts_with("cxr_"), "{v}");
    assert!(v["expires_at"].is_string(), "{v}");
}

/// The hosted daemon `ts` (setup secret [`SECRET`]) after its first
/// person's setup, in the owner's browser.
async fn set_up(ts: TestServer, clock: Arc<ManualClock>) -> Public {
    let origin = format!("http://localhost:{}", ts.addr.port());
    let res = ts
        .client
        .post(format!("{}/api/hosted/setup", ts.base))
        .header("host", format!("localhost:{}", ts.addr.port()))
        .header("origin", &origin)
        .json(&json!({"secret": SECRET, "name": "Ada"}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let cookie = res.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .strip_prefix("clax_session=")
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    Public {
        ts,
        clock,
        origin,
        cookie,
    }
}

/// `p`'s browser at another daemon on the same store, `ts`: its own port
/// and public origin, the same session.
fn at(p: &Public, ts: TestServer) -> Public {
    Public {
        origin: format!("http://localhost:{}", ts.addr.port()),
        ts,
        clock: p.clock.clone(),
        cookie: p.cookie.clone(),
    }
}

/// The owner's queues, as the Queues page lists them.
async fn owners_queues(p: &Public) -> Vec<Value> {
    let (status, v) = p
        .browser(reqwest::Method::GET, "/api/queues", Value::Null)
        .await;
    assert_eq!(status, 200, "{v}");
    v["queues"].as_array().unwrap().clone()
}

/// A token for the browser of `p`, for a fresh key.
async fn mint_in(p: &Public) -> (u16, Value) {
    let pk = sig::encode_public(&KeyPair::generate().public());
    p.browser(
        reqwest::Method::POST,
        "/_app/feedback/token",
        json!({"public_key": pk}),
    )
    .await
}

/// clax.dev's path with nothing configured: the first config request of a
/// person once the owner exists makes the instance's own queue (the
/// owner's, for the public origin, reporters seeing their own) and one
/// service grant; later requests, other people's included, and a second
/// start on the same store reuse them; a revoked grant is replaced on the
/// same queue.
#[tokio::test]
async fn a_hosted_instance_with_no_configuration_makes_its_own_queue_once() {
    let clock = Arc::new(ManualClock::at("2026-10-29T10:00:00Z"));
    let ts = TestServer::spawn_hosted(clock.clone(), Some(SECRET)).await;
    // No one signed in: refused, and nothing made.
    let res = ts
        .client
        .get(format!("{}/_app/feedback/config", ts.base))
        .send()
        .await
        .unwrap();
    let status = res.status().as_u16();
    let v: Value = res.json().await.unwrap();
    assert_eq!(
        (status, v["error"]["code"].as_str()),
        (401, Some("sign_in_required")),
        "{v}"
    );
    assert!(ts.store.queues_of(None).unwrap().is_empty());

    let mut p = set_up(ts, clock.clone()).await;
    assert!(owners_queues(&p).await.is_empty());
    let (status, v) = p
        .browser(reqwest::Method::GET, "/_app/feedback/config", Value::Null)
        .await;
    assert_eq!(status, 200);
    assert_eq!(v["enabled"], true, "{v}");
    assert_eq!(v["instance"], p.origin.as_str(), "{v}");
    let qid = v["queue"].as_str().unwrap().to_string();
    // The owner sees it on the Queues page as its admin.
    let queues = owners_queues(&p).await;
    assert_eq!(queues.len(), 1, "{queues:?}");
    assert_eq!(queues[0]["id"], qid.as_str());
    assert_eq!(queues[0]["name"], "clax-feedback");
    assert_eq!(queues[0]["role"], "admin");
    assert_eq!(queues[0]["origins"], json!([p.origin]));
    assert_eq!(queues[0]["reporters_see"], "own");
    let grants = p.ts.store.service_grants(&qid).unwrap();
    assert_eq!(grants.len(), 1);
    let (status, v) = mint_in(&p).await;
    assert_eq!(status, 200, "{v}");

    // Asked again, and by a connected person, the same queue and grant.
    let (_, v) = p
        .browser(reqwest::Method::GET, "/_app/feedback/config", Value::Null)
        .await;
    assert_eq!(v["queue"], qid.as_str(), "{v}");
    let owner = p.cookie.clone();
    let ana = p.become_person("Ana").await;
    let (_, v) = p
        .browser(reqwest::Method::GET, "/_app/feedback/config", Value::Null)
        .await;
    assert_eq!(
        (&v["enabled"], &v["queue"]),
        (&json!(true), &json!(qid)),
        "{v}"
    );
    assert_eq!(v["user"], ana.as_str(), "{v}");
    let (status, v) = mint_in(&p).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(p.ts.store.queues_of(None).unwrap().len(), 1);
    assert_eq!(p.ts.store.service_grants(&qid).unwrap(), grants);

    // A second start on the same store (another port, so another public
    // origin): the same queue and grant, the queue listing that origin.
    let ts2 =
        p.ts.reopened_hosted_with(clock.clone(), Some(SECRET), |_| {})
            .await;
    let mut p2 = at(&p, ts2);
    p2.cookie = owner;
    let (_, v) = p2
        .browser(reqwest::Method::GET, "/_app/feedback/config", Value::Null)
        .await;
    assert_eq!(
        (&v["enabled"], &v["queue"]),
        (&json!(true), &json!(qid)),
        "{v}"
    );
    assert_eq!(v["instance"], p2.origin.as_str(), "{v}");
    let (status, v) = mint_in(&p2).await;
    assert_eq!(status, 200, "{v}");
    let queues = owners_queues(&p2).await;
    assert_eq!(queues.len(), 1, "{queues:?}");
    assert_eq!(queues[0]["origins"], json!([p.origin, p2.origin]));
    assert_eq!(p2.ts.store.service_grants(&qid).unwrap(), grants);

    // The grant revoked: a new one, on the same queue, and minting goes on.
    p2.ts
        .store
        .revoke_service_grant(&AuditCtx::DAEMON, &qid, &grants[0].id)
        .unwrap();
    let (status, v) = mint_in(&p2).await;
    assert_eq!(status, 200, "{v}");
    let now = p2.ts.store.service_grants(&qid).unwrap();
    assert_eq!(now.len(), 1);
    assert_ne!(now[0].id, grants[0].id);
    assert_eq!(owners_queues(&p2).await.len(), 1);

    // An agent is still refused.
    let res = p2
        .ts
        .client
        .get(format!("{}/_app/feedback/config", p2.ts.base))
        .header("authorization", format!("Bearer {}", p2.ts.token))
        .header("x-clax-channel", "agent")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 403);
}

/// On a hosted instance an integration it was configured with wins: no
/// queue of its own is made.
#[tokio::test]
async fn a_hosted_instances_configured_integration_wins() {
    let clock = Arc::new(ManualClock::at("2026-10-29T10:00:00Z"));
    let made = Arc::new(Mutex::new(None));
    let out = made.clone();
    let ts = TestServer::spawn_hosted_with(clock.clone(), Some(SECRET), move |s| {
        let origin = format!("http://localhost:{}", s.port);
        let qid = s
            .store
            .create_queue(
                &AuditCtx::DAEMON,
                None,
                NewQueue {
                    name: "configured".into(),
                    origins: vec![origin.clone()],
                    reporters_see: ReportersSee::Own,
                },
            )
            .unwrap()
            .id;
        let (_, token, key) = s
            .store
            .create_service_grant(&AuditCtx::DAEMON, &qid, "configured")
            .unwrap();
        let grant = json!({
            "token": token.expose(),
            "private_key": base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(key.pkcs8().expose()),
        });
        let i = clax_server::integrations::feedback::integration(
            &qid,
            &origin,
            &origin,
            &grant.to_string(),
        )
        .unwrap();
        s.feedback = InstanceFeedback::Configured(Arc::new(i));
        *out.lock().unwrap() = Some(qid);
    })
    .await;
    let qid = made.lock().unwrap().take().unwrap();
    let p = set_up(ts, clock).await;
    let (_, v) = p
        .browser(reqwest::Method::GET, "/_app/feedback/config", Value::Null)
        .await;
    assert_eq!(
        (&v["enabled"], &v["queue"]),
        (&json!(true), &json!(qid)),
        "{v}"
    );
    let (status, v) = mint_in(&p).await;
    assert_eq!(status, 200, "{v}");
    let queues = owners_queues(&p).await;
    assert_eq!(queues.len(), 1, "{queues:?}");
    assert_eq!(queues[0]["name"], "configured");
}

/// A hosted instance whose configuration did not check is off: it makes
/// no queue of its own.
#[tokio::test]
async fn a_hosted_instance_whose_configuration_failed_is_off() {
    let clock = Arc::new(ManualClock::at("2026-10-29T10:00:00Z"));
    let ts = TestServer::spawn_hosted_with(clock.clone(), Some(SECRET), |s| {
        s.feedback = InstanceFeedback::Off;
    })
    .await;
    let p = set_up(ts, clock).await;
    let (_, v) = p
        .browser(reqwest::Method::GET, "/_app/feedback/config", Value::Null)
        .await;
    assert_eq!(v["enabled"], false, "{v}");
    let (status, _) = mint_in(&p).await;
    assert_eq!(status, 404);
    assert!(owners_queues(&p).await.is_empty());
}
