//! A Clax page's reporter token: `POST /api/queues/{qid}/page-reporter-token`
//! mints one for the person signed in to Clax, from Clax's own origin (the
//! shell relays a framed page's calls, web/shell/src/caps/reporter.ts), with
//! the queue's own "Clax pages" grant, which no one holds. The token is bound
//! to the request's `Origin`, which the queue must list.

use clax_core::audit::AuditCtx;
use clax_core::queue::ReportersSee;
use clax_core::sig::{self, KeyPair, SignInput};
use clax_store::queues::{NewQueue, PAGE_GRANT_NAME};
use clax_testkit::TestServer;
use serde_json::{Value, json};
use sha2::Digest;

fn client() -> reqwest::Client {
    reqwest::Client::builder().no_proxy().build().unwrap()
}

/// A queue listing `origins`, made by the daemon (no one holds it).
fn queue(ts: &TestServer, origins: Vec<String>) -> String {
    ts.store
        .create_queue(
            &AuditCtx::DAEMON,
            None,
            NewQueue {
                name: "Pages".into(),
                origins,
                reporters_see: ReportersSee::Own,
            },
        )
        .unwrap()
        .id
}

fn path(qid: &str) -> String {
    format!("/api/queues/{qid}/page-reporter-token")
}

fn host(ts: &TestServer) -> String {
    ts.base.strip_prefix("http://").unwrap().to_string()
}

/// The mint as the shell sends it: `cookie`, from `origin` (none: no
/// `Origin`), for `key`.
async fn mint(
    ts: &TestServer,
    qid: &str,
    cookie: Option<&str>,
    proof: bool,
    origin: Option<&str>,
    key: &KeyPair,
) -> (u16, Value) {
    let mut req = client()
        .post(format!("{}{}", ts.base, path(qid)))
        .json(&json!({"public_key": sig::encode_public(&key.public())}));
    if let Some(c) = cookie {
        req = req.header("cookie", c);
    }
    if proof {
        req = req.header(clax_http::local_trust::PROOF_HEADER, ts.owner_proof());
    }
    if let Some(o) = origin {
        req = req.header("origin", o);
    }
    let res = req.send().await.unwrap();
    let status = res.status().as_u16();
    (status, res.json().await.unwrap_or(Value::Null))
}

/// Files a report with `token` and `key`, from `origin`, as the shell relays it.
async fn file(
    ts: &TestServer,
    qid: &str,
    token: &str,
    key: &KeyPair,
    origin: &str,
) -> (u16, Value) {
    let boundary = "clax-testboundary";
    let mut body = Vec::new();
    let anchor = clax_testkit::element_anchor().to_string();
    for (name, value) in [
        ("url", "https://clax.test/a/abc"),
        ("title", "Page"),
        ("anchor", anchor.as_str()),
        ("body", "The chart is empty"),
    ] {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\ncontent-disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
            )
            .as_bytes(),
        );
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    let pq = format!("/api/queues/{qid}/reporter/reports");
    let nonce = sig::new_nonce();
    let signature = key
        .sign(&SignInput {
            method: "POST",
            path_and_query: &pq,
            host: &host(ts),
            t: ts.store.now_utc().timestamp(),
            nonce: &nonce,
            body_sha256: sha2::Sha256::digest(&body).into(),
            token_sha256: Some(clax_core::secret::sha256(token)),
            agent_headers_sha256: sig::no_agent_headers_sha256(),
        })
        .unwrap()
        .to_string();
    let res = client()
        .post(format!("{}{pq}", ts.base))
        .header("authorization", format!("Clax-Reporter {token}"))
        .header("clax-signature", signature)
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .header("origin", origin)
        .body(body)
        .send()
        .await
        .unwrap();
    let status = res.status().as_u16();
    (status, res.json().await.unwrap_or(Value::Null))
}

fn page_grants(ts: &TestServer, qid: &str) -> Vec<(String, bool)> {
    let conn = rusqlite::Connection::open(ts.home.db_path()).unwrap();
    conn.busy_timeout(std::time::Duration::from_secs(10))
        .unwrap();
    let mut stmt = conn
        .prepare("SELECT id, revoked_at IS NULL FROM queue_service_grants WHERE queue_id = ?1 AND name = ?2 ORDER BY created_at, id")
        .unwrap();
    stmt.query_map(rusqlite::params![qid, PAGE_GRANT_NAME], |r| {
        Ok((r.get(0)?, r.get(1)?))
    })
    .unwrap()
    .collect::<Result<_, _>>()
    .unwrap()
}

#[tokio::test]
async fn a_signed_in_person_files_from_clax_as_their_public_id() {
    let ts = TestServer::spawn().await;
    let qid = queue(&ts, vec![ts.base.clone()]);
    let ana = ts.person("Ana").await;
    let key = KeyPair::generate();
    let (status, v) = mint(
        &ts,
        &qid,
        Some(&format!("clax_viewer={}", ana.cookie)),
        false,
        Some(&ts.base),
        &key,
    )
    .await;
    assert_eq!(status, 200, "{v}");
    assert!(
        v["expires_at"].is_string() || v["expires_at"].is_number(),
        "{v}"
    );
    let (status, filed) = file(&ts, &qid, v["token"].as_str().unwrap(), &key, &ts.base).await;
    assert_eq!(status, 201, "{filed}");
    assert_eq!(filed["report"]["reporter_id"], ana.public_id.as_str());
}

#[tokio::test]
async fn the_owner_files_as_their_public_id() {
    let ts = TestServer::spawn().await;
    let qid = queue(&ts, vec![ts.base.clone()]);
    let owner = ts.owner_public_id().await;
    let key = KeyPair::generate();
    let (status, v) = mint(
        &ts,
        &qid,
        Some(&ts.owner_cookie()),
        true,
        Some(&ts.base),
        &key,
    )
    .await;
    assert_eq!(status, 200, "{v}");
    let (status, filed) = file(&ts, &qid, v["token"].as_str().unwrap(), &key, &ts.base).await;
    assert_eq!(status, 201, "{filed}");
    assert_eq!(filed["report"]["reporter_id"], owner.as_str());
}

#[tokio::test]
async fn no_one_signed_in_gets_no_token() {
    let ts = TestServer::spawn().await;
    let qid = queue(&ts, vec![ts.base.clone()]);
    let (status, v) = mint(&ts, &qid, None, false, Some(&ts.base), &KeyPair::generate()).await;
    assert_eq!(status, 401, "{v}");
    assert!(page_grants(&ts, &qid).is_empty());
}

#[tokio::test]
async fn an_agent_gets_no_token() {
    let ts = TestServer::spawn().await;
    let qid = queue(&ts, vec![ts.base.clone()]);
    let res = client()
        .post(format!("{}{}", ts.base, path(&qid)))
        .header("authorization", format!("Bearer {}", ts.token))
        .header("x-clax-channel", "agent")
        .json(&json!({"public_key": sig::encode_public(&KeyPair::generate().public())}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 403);
    let v: Value = res.json().await.unwrap();
    assert_eq!(v["error"]["code"], "not_for_agents", "{v}");
}

#[tokio::test]
async fn a_queue_that_does_not_list_clax_is_refused() {
    let ts = TestServer::spawn().await;
    let qid = queue(&ts, vec!["https://site.example".into()]);
    let ana = ts.person("Ana").await;
    let (status, v) = mint(
        &ts,
        &qid,
        Some(&format!("clax_viewer={}", ana.cookie)),
        false,
        Some(&ts.base),
        &KeyPair::generate(),
    )
    .await;
    assert_eq!(status, 403, "{v}");
    assert_eq!(v["error"]["code"], "wrong_origin", "{v}");
    // Asking leaves nothing behind on a queue that never listed Clax.
    assert!(page_grants(&ts, &qid).is_empty());
}

#[tokio::test]
async fn only_clax_s_own_origin_mints() {
    let ts = TestServer::spawn().await;
    let qid = queue(&ts, vec![ts.base.clone(), "https://evil.example".into()]);
    let ana = ts.person("Ana").await;
    let cookie = format!("clax_viewer={}", ana.cookie);
    let (status, v) = mint(
        &ts,
        &qid,
        Some(&cookie),
        false,
        Some("https://evil.example"),
        &KeyPair::generate(),
    )
    .await;
    assert_eq!(status, 403, "{v}");
    assert_eq!(v["error"]["code"], "forbidden_origin", "{v}");
    // No Origin: nothing to bind the token to.
    let (status, v) = mint(&ts, &qid, Some(&cookie), false, None, &KeyPair::generate()).await;
    assert_eq!(status, 403, "{v}");
    assert_eq!(v["error"]["code"], "origin_required", "{v}");
}

#[tokio::test]
async fn no_such_queue_is_404() {
    let ts = TestServer::spawn().await;
    let ana = ts.person("Ana").await;
    let (status, v) = mint(
        &ts,
        "01NOSUCHQUEUE00000000000000",
        Some(&format!("clax_viewer={}", ana.cookie)),
        false,
        Some(&ts.base),
        &KeyPair::generate(),
    )
    .await;
    assert_eq!(status, 404, "{v}");
}

#[tokio::test]
async fn the_page_grant_is_kept_made_again_once_revoked_and_its_name_reserved() {
    let ts = TestServer::spawn().await;
    let qid = queue(&ts, vec![ts.base.clone()]);
    let ana = ts.person("Ana").await;
    let cookie = format!("clax_viewer={}", ana.cookie);
    for _ in 0..2 {
        let (status, v) = mint(
            &ts,
            &qid,
            Some(&cookie),
            false,
            Some(&ts.base),
            &KeyPair::generate(),
        )
        .await;
        assert_eq!(status, 200, "{v}");
    }
    let grants = page_grants(&ts, &qid);
    assert_eq!(grants.len(), 1, "{grants:?}");

    // Revoking it ends the page tokens it minted; the next mint makes a new one.
    let key = KeyPair::generate();
    let (_, old) = mint(&ts, &qid, Some(&cookie), false, Some(&ts.base), &key).await;
    ts.store
        .revoke_service_grant(&AuditCtx::DAEMON, &qid, &grants[0].0)
        .unwrap();
    let (status, _) = file(&ts, &qid, old["token"].as_str().unwrap(), &key, &ts.base).await;
    assert_eq!(status, 401);
    let (status, v) = mint(
        &ts,
        &qid,
        Some(&cookie),
        false,
        Some(&ts.base),
        &KeyPair::generate(),
    )
    .await;
    assert_eq!(status, 200, "{v}");
    let grants = page_grants(&ts, &qid);
    assert_eq!(
        grants.iter().filter(|(_, live)| *live).count(),
        1,
        "{grants:?}"
    );
    assert_eq!(grants.len(), 2, "{grants:?}");

    // No one makes a grant of that name by hand.
    let err = ts
        .store
        .create_service_grant(&AuditCtx::DAEMON, &qid, "clax pages")
        .unwrap_err();
    assert!(err.to_string().contains("Clax pages"), "{err}");
}

/// A page with the queue's tag, published by the owner: its artifact ID.
async fn tagged_page(ts: &TestServer, qid: &str) -> String {
    let html = format!(
        "<!doctype html><h1>Tagged</h1><script src=\"/_clax/overlay.js\" data-container=\"{qid}\" data-auth=\"clax:page\"></script>"
    );
    let res = ts
        .post_json(
            "/api/artifacts",
            json!({"title": "Tagged", "contract": "clax@1.0", "files": {"index.html": {"content": html, "encoding": "utf8"}}}),
        )
        .await;
    let status = res.status();
    let v: Value = res.json().await.unwrap();
    assert_eq!(status, 201, "{v}");
    v["artifact"]["id"].as_str().unwrap().to_string()
}

/// The page policies of `res`, joined.
fn policies(res: &reqwest::Response) -> String {
    res.headers()
        .get_all("content-security-policy")
        .iter()
        .map(|v| v.to_str().unwrap())
        .collect::<Vec<_>>()
        .join(" | ")
}

/// A framed page's address opened alone, with no shell to relay for it: the
/// page is served, sandboxed, so its calls carry `Origin: null`, which gets
/// no token and may not present one, even as the owner on a queue that
/// lists Clax. The same calls from the shell's origin pass.
#[tokio::test]
async fn a_frame_address_opened_alone_does_not_file() {
    const TRUSTED: &str = "clax.example.ts.net";
    const OWNER: &str = "owner@example";
    let ts = TestServer::spawn_with(|s| {
        s.trusted_hosts = vec![TRUSTED.to_string()].into();
        s.tailscale_identity = true;
        s.owner_tailscale_login = Some(std::sync::Arc::from(OWNER));
        s.trusted_host_frames = true;
    })
    .await;
    let shell = format!("https://{TRUSTED}");
    let qid = queue(&ts, vec![shell.clone()]);
    let aid = tagged_page(&ts, &qid).await;
    let page = client()
        .get(format!("{}/_clax/frame/{aid}/_clax/v/1/", ts.base))
        .header("host", TRUSTED)
        .header("tailscale-user-login", OWNER)
        .header("sec-fetch-site", "none")
        .send()
        .await
        .unwrap();
    assert_eq!(page.status(), 200);
    let csp = policies(&page);
    assert!(csp.contains("sandbox allow-scripts"), "{csp}");
    assert!(!csp.contains("allow-same-origin"), "{csp}");

    let key = KeyPair::generate();
    let ask = |origin: String, site: &'static str| {
        client()
            .post(format!("{}{}", ts.base, path(&qid)))
            .header("host", TRUSTED)
            .header("tailscale-user-login", OWNER)
            .header("origin", origin)
            .header("sec-fetch-site", site)
            .json(&json!({"public_key": sig::encode_public(&key.public())}))
            .send()
    };
    let res = ask("null".into(), "cross-site").await.unwrap();
    assert!(matches!(res.status().as_u16(), 401 | 403), "{res:?}");
    assert!(page_grants(&ts, &qid).is_empty());

    let res = ask(shell.clone(), "same-origin").await.unwrap();
    let status = res.status();
    let v: Value = res.json().await.unwrap();
    assert_eq!(status, 200, "{v}");
    let token = v["token"].as_str().unwrap();
    let (status, v) = file(&ts, &qid, token, &key, "null").await;
    assert_eq!(status, 403, "{v}");
    let (status, v) = file(&ts, &qid, token, &key, &shell).await;
    assert_eq!(status, 201, "{v}");
}

/// A page on its artifact's own site host does not file, even on a queue
/// that lists the site: its policy keeps its calls to the site, the site
/// serves no mint and no reporter route, and Clax's own mint refuses the
/// site's origin.
#[tokio::test]
async fn a_page_on_its_own_site_does_not_file() {
    let ts = TestServer::spawn().await;
    // The site's origin is the artifact's, so the page comes first.
    let aid = tagged_page(&ts, "any").await;
    let site = format!("http://{}", ts.site_host(&aid));
    let qid = queue(&ts, vec![ts.base.clone(), site.clone()]);
    let anon = ts.site_get_anon(&aid, "/_clax/v/1/").await;
    assert_eq!(anon.status(), 401);
    let page = ts.site_get(&aid, "/_clax/v/1/").await;
    assert_eq!(page.status(), 200);
    let csp = policies(&page);
    assert!(csp.contains("connect-src 'self'"), "{csp}");
    assert!(csp.contains("script-src 'self'"), "{csp}");

    let cookie = ts.site_cookie(&aid).await;
    let body = json!({"public_key": sig::encode_public(&KeyPair::generate().public())});
    for p in [
        path(&qid),
        format!("/_clax{}", path(&qid)),
        format!("/api/queues/{qid}/reporter/reports"),
        format!("/_clax/api/queues/{qid}/reporter/reports"),
    ] {
        let res = client()
            .post(format!("{}{p}", ts.base))
            .header("host", ts.site_host(&aid))
            .header("cookie", &cookie)
            .header("origin", &site)
            .json(&body)
            .send()
            .await
            .unwrap();
        assert!(matches!(res.status().as_u16(), 404 | 405), "{p}: {res:?}");
    }
    // Clax's own mint, from the site's origin: the owner's session counts
    // for nothing there, and a connected person's is refused.
    let (status, v) = mint(
        &ts,
        &qid,
        Some(&ts.owner_cookie()),
        true,
        Some(&site),
        &KeyPair::generate(),
    )
    .await;
    assert_eq!(status, 401, "{v}");
    let ana = ts.person("Ana").await;
    let (status, v) = mint(
        &ts,
        &qid,
        Some(&format!("clax_viewer={}", ana.cookie)),
        false,
        Some(&site),
        &KeyPair::generate(),
    )
    .await;
    assert_eq!(status, 403, "{v}");
    assert_eq!(v["error"]["code"], "forbidden_origin", "{v}");
    assert!(page_grants(&ts, &qid).is_empty());
}
