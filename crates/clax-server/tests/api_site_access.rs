//! Who reads an artifact's site (`clax_http::site_access`): a site session
//! made by a one-use code from the shell (`POST
//! /api/artifacts/<id>/site-code`) or the public host's `/site-signin`,
//! checked against the holder's right on every request.

use clax_core::working::ManualClock;
use clax_testkit::TestServer;
use futures::StreamExt;
use reqwest::header::{ACCEPT, COOKIE, HOST, LOCATION, ORIGIN, SET_COOKIE};
use serde_json::{Value, json};
use std::sync::Arc;

const SECRET: &str = "the setup secret";
/// The handshake state this file's browser holds ([`Site::redeem`]).
const STATE: &str = "this-browsers-state";

/// A hosted daemon on a stopped clock, whose sites are `<id>.localhost`.
struct Site {
    ts: TestServer,
    clock: Arc<ManualClock>,
    origin: String,
    /// Sends no redirect on.
    raw: reqwest::Client,
}

/// A browser: its clax.dev session cookie, if any.
#[derive(Clone, Default)]
struct Browser {
    cookie: Option<String>,
}

impl Site {
    async fn new() -> Site {
        let clock = Arc::new(ManualClock::at("2026-10-22T10:00:00Z"));
        let ts = TestServer::spawn_hosted(clock.clone(), Some(SECRET)).await;
        let origin = format!("http://localhost:{}", ts.addr.port());
        let raw = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        Site {
            ts,
            clock,
            origin,
            raw,
        }
    }

    fn public_host(&self) -> String {
        format!("localhost:{}", self.ts.addr.port())
    }

    /// A request on the public host from `b`, as the shell makes it.
    fn public(&self, b: &Browser, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        let mut r = self
            .raw
            .request(method.clone(), format!("{}{path}", self.ts.base))
            .header(HOST, self.public_host());
        if method != reqwest::Method::GET {
            r = r.header(ORIGIN, &self.origin);
        }
        if let Some(c) = &b.cookie {
            r = r.header(COOKIE, format!("clax_session={c}"));
        }
        r
    }

    async fn send(
        &self,
        b: &Browser,
        method: reqwest::Method,
        path: &str,
        body: Value,
    ) -> (u16, Value) {
        let r = self
            .public(b, method, path)
            .json(&body)
            .send()
            .await
            .unwrap();
        let s = r.status().as_u16();
        (s, r.json().await.unwrap_or(Value::Null))
    }

    /// Signs `b` in through `path`, which answers with the session cookie.
    async fn sign_in(&self, b: &mut Browser, path: &str, body: Value) {
        let r = self
            .public(b, reqwest::Method::POST, path)
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200, "{path}");
        let c = r.headers()[SET_COOKIE].to_str().unwrap();
        b.cookie = Some(
            c.strip_prefix("clax_session=")
                .unwrap()
                .split(';')
                .next()
                .unwrap()
                .to_string(),
        );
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

    /// A person with their own space alone, invited by `owner`; and their
    /// public ID.
    async fn member(&self, owner: &Browser, name: &str) -> (Browser, String) {
        let (s, v) = self
            .send(
                owner,
                reqwest::Method::POST,
                "/api/people/invites",
                json!({"name": name}),
            )
            .await;
        assert_eq!(s, 201, "{v}");
        let code = v["invite"]["url"]
            .as_str()
            .unwrap()
            .rsplit('/')
            .next()
            .unwrap()
            .to_string();
        let mut b = Browser::default();
        self.sign_in(
            &mut b,
            &format!("/api/hosted/invites/{code}/accept"),
            json!({}),
        )
        .await;
        let (_, me) = self
            .send(&b, reqwest::Method::GET, "/api/hosted/me", Value::Null)
            .await;
        let pid = me["person"]["public_id"].as_str().unwrap().to_string();
        (b, pid)
    }

    async fn artifact(&self, title: &str) -> String {
        self.ts
            .publish(
                title,
                &[
                    ("index.html", &format!("<h1>{title}</h1>")),
                    ("a.css", "p{}"),
                ],
            )
            .await["artifact"]["id"]
            .as_str()
            .unwrap()
            .to_string()
    }

    fn site_host(&self, aid: &str) -> String {
        self.ts.site_host(aid)
    }

    /// `b`'s site code for `aid`, bound to [`STATE`] unless `body` names
    /// a state: the status, and the `src` it answers.
    async fn code(&self, b: &Browser, aid: &str, mut body: Value) -> (u16, String) {
        if body.get("state").is_none() {
            body["state"] = json!(STATE);
        }
        let (s, v) = self
            .send(
                b,
                reqwest::Method::POST,
                &format!("/api/artifacts/{aid}/site-code"),
                body,
            )
            .await;
        (s, v["src"].as_str().unwrap_or_default().to_string())
    }

    /// Follows `src` on `aid`'s site host with [`STATE`]'s cookie: the
    /// response, unfollowed.
    async fn redeem(&self, aid: &str, src: &str) -> reqwest::Response {
        self.redeem_as(aid, src, Some(STATE)).await
    }

    /// [`Site::redeem`] by a browser holding `state` (none: no state cookie).
    async fn redeem_as(&self, aid: &str, src: &str, state: Option<&str>) -> reqwest::Response {
        let path = &src[src.find("/_clax/session").expect("a session address")..];
        let mut r = self
            .raw
            .get(format!("{}{path}", self.ts.base))
            .header(HOST, self.site_host(aid));
        if let Some(st) = state {
            r = r.header(COOKIE, format!("clax_site_state={st}"));
        }
        r.send().await.unwrap()
    }

    /// The `Cookie` header of the site session `src` makes.
    async fn session(&self, aid: &str, src: &str) -> String {
        let r = self.redeem(aid, src).await;
        assert_eq!(r.status(), 302);
        let c = r.headers()[SET_COOKIE].to_str().unwrap();
        c.split(';').next().unwrap().to_string()
    }

    /// A subresource `GET` on `aid`'s site host with `cookie`.
    async fn on_site(&self, aid: &str, path: &str, cookie: Option<&str>) -> reqwest::Response {
        let mut r = self
            .raw
            .get(format!("{}{path}", self.ts.base))
            .header(HOST, self.site_host(aid));
        if let Some(c) = cookie {
            r = r.header(COOKIE, c);
        }
        r.send().await.unwrap()
    }
}

/// Whether `r` sets a site session's cookie.
fn sets_session(r: &reqwest::Response) -> bool {
    r.headers()
        .get_all(SET_COOKIE)
        .iter()
        .any(|c| c.to_str().unwrap().starts_with("clax_site="))
}

fn code_of(v: &Value) -> &str {
    v["error"]["code"].as_str().unwrap_or_default()
}

#[tokio::test]
async fn a_private_site_without_a_session_redirects_to_site_signin() {
    let site = Site::new().await;
    let aid = site.artifact("Plan").await;
    let r = site
        .raw
        .get(format!("{}/", site.ts.base))
        .header(HOST, site.site_host(&aid))
        .header(ACCEPT, "text/html,application/xhtml+xml")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 302);
    let host = site.site_host(&aid).replace(':', "%3A");
    let to = r.headers()[LOCATION].to_str().unwrap().to_string();
    let prefix = format!("{}/site-signin?host={host}&next=%2F&state=", site.origin);
    assert!(to.starts_with(&prefix), "{to}");
    // The handshake's state, named in the address and held by the browser.
    let state = &to[prefix.len()..];
    let set = r.headers()[SET_COOKIE].to_str().unwrap();
    assert!(
        set.starts_with(&format!(
            "clax_site_state={state}; Path=/; Max-Age=600; HttpOnly"
        )),
        "{set}"
    );
    assert!(
        set.contains("SameSite=Lax") && !set.contains("Partitioned"),
        "{set}"
    );
    assert_eq!(r.headers()["referrer-policy"], "no-referrer");
    assert_eq!(r.headers()["cache-control"], "private, no-store");
    let r = site
        .raw
        .get(format!("{}/a.css?x=1", site.ts.base))
        .header(HOST, site.site_host(&aid))
        .header("sec-fetch-mode", "navigate")
        .header("sec-fetch-dest", "document")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 302);
    assert!(
        r.headers()[LOCATION]
            .to_str()
            .unwrap()
            .contains("&next=%2Fa.css%3Fx%3D1&state="),
        "{:?}",
        r.headers()[LOCATION]
    );
}

#[tokio::test]
async fn a_private_sites_subresource_without_a_session_is_401() {
    let site = Site::new().await;
    let aid = site.artifact("Plan").await;
    for p in [
        "/",
        "/a.css",
        "/_clax/v/1/",
        "/_clax/blob/01J9Z3K4M5N6P7Q8R9S0T1V2W3",
        "/_blob/x",
    ] {
        let r = site.on_site(&aid, p, None).await;
        assert_eq!(r.status(), 401, "{p}");
        let v: Value = r.json().await.unwrap();
        assert_eq!(code_of(&v), "site_session_required", "{p}");
    }
    // Health and the bridge's files are no one's.
    assert_eq!(
        site.on_site(&aid, "/_clax/healthz", None).await.status(),
        200
    );
    assert_eq!(site.on_site(&aid, "/_clax/nope", None).await.status(), 404);
}

#[tokio::test]
async fn the_shell_code_signs_the_frame_in_and_the_cookie_is_partitioned() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let (s, src) = site
        .code(
            &owner,
            &aid,
            json!({"next": "/_clax/v/1/", "partitioned": true}),
        )
        .await;
    assert_eq!(s, 200);
    assert!(
        src.starts_with(&format!(
            "http://{}/_clax/session?code=",
            site.site_host(&aid)
        )),
        "{src}"
    );
    assert!(src.ends_with("&next=%2F_clax%2Fv%2F1%2F"), "{src}");
    let r = site.redeem(&aid, &src).await;
    assert_eq!(r.status(), 302);
    assert_eq!(r.headers()[LOCATION], "/_clax/v/1/");
    assert_eq!(r.headers()["referrer-policy"], "no-referrer");
    let set = r.headers()[SET_COOKIE].to_str().unwrap().to_string();
    for attr in [
        "clax_site=",
        "HttpOnly",
        "SameSite=None",
        "Partitioned",
        "Secure",
        "Path=/",
    ] {
        assert!(set.contains(attr), "{attr}: {set}");
    }
    assert!(!set.contains("Domain"), "{set}");
    let cookie = set.split(';').next().unwrap();
    let r = site.on_site(&aid, "/", Some(cookie)).await;
    assert_eq!(r.status(), 200);
    assert!(r.text().await.unwrap().contains("<h1>Plan</h1>"));
    // A top-level code's cookie is `SameSite=Lax`, unpartitioned.
    let (_, src) = site.code(&owner, &aid, json!({})).await;
    let r = site.redeem(&aid, &src).await;
    let set = r.headers()[SET_COOKIE].to_str().unwrap();
    assert!(
        set.contains("SameSite=Lax") && !set.contains("Partitioned"),
        "{set}"
    );
    // An agent's credential mints none; neither does no one.
    let (s, _) = site.code(&Browser::default(), &aid, json!({})).await;
    assert_eq!(s, 404, "the artifact is not shared by link");
}

#[tokio::test]
async fn a_code_is_single_use_and_expires_after_sixty_seconds() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let (_, src) = site.code(&owner, &aid, json!({})).await;
    site.session(&aid, &src).await;
    let again = site.redeem(&aid, &src).await;
    assert_eq!(again.status(), 302);
    assert!(!sets_session(&again));
    assert!(
        again.headers()[LOCATION]
            .to_str()
            .unwrap()
            .starts_with(&format!("{}/site-signin?", site.origin))
    );
    let (_, late) = site.code(&owner, &aid, json!({})).await;
    site.clock.advance(61);
    let r = site.redeem(&aid, &late).await;
    assert!(!sets_session(&r));
    assert!(
        r.headers()[LOCATION]
            .to_str()
            .unwrap()
            .contains("/site-signin?")
    );
}

#[tokio::test]
async fn revoking_a_share_ends_the_site_session_on_the_next_request() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let (sam, sam_pid) = site.member(&owner, "Sam").await;
    let (s, _) = site.code(&sam, &aid, json!({})).await;
    assert_eq!(s, 404, "not Sam's to read yet");
    let shares = format!("/api/hosted/artifacts/{aid}/shares");
    let (s, v) = site
        .send(
            &owner,
            reqwest::Method::PUT,
            &shares,
            json!({"person": sam_pid, "access": "viewer"}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let share = v["share"]["id"].as_str().unwrap().to_string();
    let (s, src) = site.code(&sam, &aid, json!({})).await;
    assert_eq!(s, 200);
    let cookie = site.session(&aid, &src).await;
    assert_eq!(site.on_site(&aid, "/", Some(&cookie)).await.status(), 200);
    let (s, _) = site
        .send(
            &owner,
            reqwest::Method::DELETE,
            &format!("{shares}/{share}"),
            Value::Null,
        )
        .await;
    assert!(s == 200 || s == 204, "{s}");
    assert_eq!(site.on_site(&aid, "/", Some(&cookie)).await.status(), 401);
    assert_eq!(
        site.on_site(&aid, "/a.css", Some(&cookie)).await.status(),
        401
    );
}

#[tokio::test]
async fn signing_out_ends_the_browsers_site_sessions() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let (_, src) = site.code(&owner, &aid, json!({"partitioned": true})).await;
    let cookie = site.session(&aid, &src).await;
    assert_eq!(site.on_site(&aid, "/", Some(&cookie)).await.status(), 200);
    let (s, _) = site
        .send(
            &owner,
            reqwest::Method::POST,
            "/api/hosted/signout",
            json!({}),
        )
        .await;
    assert!(s == 200 || s == 204, "{s}");
    assert_eq!(site.on_site(&aid, "/", Some(&cookie)).await.status(), 401);
}

#[tokio::test]
async fn a_link_viewer_reads_without_signing_in_until_the_link_is_turned_off() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let link = format!("/api/hosted/artifacts/{aid}/link");
    let (s, v) = site
        .send(
            &owner,
            reqwest::Method::PUT,
            &link,
            json!({"access": "viewer"}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let anon = Browser::default();
    let (s, src) = site.code(&anon, &aid, json!({"partitioned": true})).await;
    assert_eq!(s, 200);
    let cookie = site.session(&aid, &src).await;
    assert_eq!(site.on_site(&aid, "/", Some(&cookie)).await.status(), 200);
    // At the top level, `/site-signin` makes one with no sign-in too.
    let host = site.site_host(&aid);
    let r = site
        .public(
            &anon,
            reqwest::Method::GET,
            &format!("/site-signin?host={host}&next=%2Fa.css&state={STATE}"),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 302);
    let to = r.headers()[LOCATION].to_str().unwrap().to_string();
    let top = site.session(&aid, &to).await;
    assert_eq!(site.on_site(&aid, "/a.css", Some(&top)).await.status(), 200);
    site.send(&owner, reqwest::Method::PUT, &link, json!({"access": null}))
        .await;
    for c in [&cookie, &top] {
        assert_eq!(site.on_site(&aid, "/", Some(c)).await.status(), 401);
    }
}

#[tokio::test]
async fn a_site_session_is_for_one_artifact() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let (a, b) = (site.artifact("A").await, site.artifact("B").await);
    let (_, src) = site.code(&owner, &a, json!({})).await;
    // A's code redeems on A's host alone.
    let r = site.redeem(&b, &src).await;
    assert!(!sets_session(&r));
    let (_, src) = site.code(&owner, &a, json!({})).await;
    let cookie = site.session(&a, &src).await;
    assert_eq!(site.on_site(&a, "/", Some(&cookie)).await.status(), 200);
    assert_eq!(site.on_site(&b, "/", Some(&cookie)).await.status(), 401);
}

#[tokio::test]
async fn a_session_expires_after_an_hour_unused_and_renews_by_use() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let (_, src) = site.code(&owner, &aid, json!({})).await;
    let cookie = site.session(&aid, &src).await;
    for _ in 0..3 {
        site.clock.advance(3599);
        assert_eq!(site.on_site(&aid, "/", Some(&cookie)).await.status(), 200);
    }
    site.clock.advance(3600);
    assert_eq!(site.on_site(&aid, "/", Some(&cookie)).await.status(), 401);
}

#[tokio::test]
async fn next_never_leaves_the_site_host() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let (_, src) = site
        .code(&owner, &aid, json!({"next": "https://evil.example/"}))
        .await;
    assert!(src.ends_with("&next=%2F"), "{src}");
    for evil in [
        "https%3A%2F%2Fevil.example%2F",
        "%2F%2Fevil.example",
        "%2F%5Cevil.example",
    ] {
        let (_, src) = site.code(&owner, &aid, json!({})).await;
        let src = format!("{}&next={evil}", src.split("&next=").next().unwrap());
        let r = site.redeem(&aid, &src).await;
        assert_eq!(r.headers()[LOCATION], "/", "{evil}");
    }
}

#[tokio::test]
async fn site_signin_signs_in_checks_the_right_and_sends_the_browser_back() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let host = site.site_host(&aid);
    let at = |b: &Browser, q: String| {
        let r = site.public(
            b,
            reqwest::Method::GET,
            &format!("/site-signin?{q}&state={STATE}"),
        );
        async move { r.send().await.unwrap() }
    };
    for q in [
        "host=nope.localhost&next=%2F".to_string(),
        format!("host={aid}.evil.example&next=%2F"),
        String::from("next=%2F"),
    ] {
        assert_eq!(at(&owner, q.clone()).await.status(), 404, "{q}");
    }
    let r = at(&Browser::default(), format!("host={host}&next=%2F")).await;
    assert_eq!(r.status(), 302);
    assert!(
        r.headers()[LOCATION]
            .to_str()
            .unwrap()
            .starts_with("/signin?next="),
        "{:?}",
        r.headers()[LOCATION]
    );
    assert_eq!(r.headers()["referrer-policy"], "no-referrer");
    let (sam, _) = site.member(&owner, "Sam").await;
    let r = at(&sam, format!("host={host}&next=%2F")).await;
    assert_eq!(r.status(), 302);
    assert_eq!(
        r.headers()[LOCATION],
        format!("/a/{aid}"),
        "no right: the page says so"
    );
    let r = at(&owner, format!("host={host}&next=%2Fa.css")).await;
    assert_eq!(r.status(), 302);
    let to = r.headers()[LOCATION].to_str().unwrap().to_string();
    assert!(
        to.starts_with(&format!("http://{host}/_clax/session?code=")),
        "{to}"
    );
    let red = site.redeem(&aid, &to).await;
    assert_eq!(red.headers()[LOCATION], "/a.css");
    let set = red.headers()[SET_COOKIE].to_str().unwrap();
    assert!(
        set.contains("SameSite=Lax") && !set.contains("Partitioned"),
        "{set}"
    );
}

#[tokio::test]
async fn a_local_daemons_owner_holds_the_site_and_no_one_else() {
    let ts = TestServer::spawn().await;
    let aid = ts.publish("Doc", &[("index.html", "<p>doc")]).await["artifact"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(ts.site_get_anon(&aid, "/").await.status(), 401);
    assert_eq!(ts.site_get(&aid, "/").await.status(), 200);
    let r = ts
        .client
        .post(format!("{}/api/artifacts/{aid}/site-code", ts.base))
        .header("cookie", format!("clax_viewer={}", ts.local_browser()))
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 404, "only the owner's credential mints a code");
}

#[tokio::test]
async fn a_frame_starts_its_handshake_with_a_state_the_shell_binds_its_code_to() {
    let ts = TestServer::spawn().await;
    let aid = ts.publish("Doc", &[("index.html", "<p>doc")]).await["artifact"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let raw = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    // The frame's first page: a state in a partitioned cookie, handed to
    // the shell's origin alone by a script only it runs.
    let r = raw
        .get(format!(
            "{}/_clax/session/start?next=%2F_clax%2Fv%2F1%2F",
            ts.base
        ))
        .header(HOST, ts.site_host(&aid))
        .header("sec-fetch-dest", "iframe")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    // A local daemon's shell, on any of its loopback names.
    let port = ts.addr.port();
    let shells = format!("http://localhost:{port} http://127.0.0.1:{port}");
    let shell_list = format!("[\"http://localhost:{port}\",\"http://127.0.0.1:{port}\"]");
    let csp = r.headers()["content-security-policy"]
        .to_str()
        .unwrap()
        .to_string();
    assert!(
        csp.starts_with("default-src 'none'; script-src 'nonce-"),
        "{csp}"
    );
    assert!(
        csp.ends_with(&format!("; frame-ancestors {shells}")),
        "{csp}"
    );
    assert_eq!(r.headers()["cache-control"], "no-store");
    let set = r.headers()[SET_COOKIE].to_str().unwrap().to_string();
    assert!(
        set.contains("Path=/;") && set.contains("Partitioned") && set.contains("HttpOnly"),
        "{set}"
    );
    let state = set
        .strip_prefix("clax_site_state=")
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let html = r.text().await.unwrap();
    assert!(
        html.contains(&format!(
            "for(const o of {shell_list})parent.postMessage({{\"next\":\"/_clax/v/1/\",\"state\":\"{state}\",\"type\":\"clax:site-state\"}},o);"
        )),
        "{html}"
    );
    // Another tab's frame starting while this one signs in shares the
    // state the browser holds, so neither undoes the other's.
    let again = raw
        .get(format!("{}/_clax/session/start?next=%2F", ts.base))
        .header(HOST, ts.site_host(&aid))
        .header("sec-fetch-dest", "iframe")
        .header(COOKIE, format!("clax_site_state={state}"))
        .send()
        .await
        .unwrap();
    assert!(
        again.headers()[SET_COOKIE]
            .to_str()
            .unwrap()
            .starts_with(&format!("clax_site_state={state};"))
    );
    // The shell asks for a code bound to it; the frame redeems it beside
    // its state cookie, which a frame's redemption keeps for those tabs.
    let code = |state: Option<&str>| {
        let mut body = json!({"next": "/_clax/v/1/", "partitioned": true});
        if let Some(st) = state {
            body["state"] = json!(st);
        }
        let req = ts
            .authed(
                ts.client
                    .post(format!("{}/api/artifacts/{aid}/site-code", ts.base)),
            )
            .json(&body);
        async move { req.send().await.unwrap() }
    };
    let r = code(None).await;
    assert_eq!(r.status(), 400, "a code needs a state");
    assert_eq!(
        r.json::<Value>().await.unwrap()["error"]["code"],
        "invalid_args"
    );
    let src: Value = code(Some(&state)).await.json().await.unwrap();
    let src = src["src"].as_str().unwrap();
    let r = raw
        .get(format!(
            "{}{}",
            ts.base,
            &src[src.find("/_clax/session").unwrap()..]
        ))
        .header(HOST, ts.site_host(&aid))
        .header(COOKIE, format!("clax_site_state={state}"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.headers()[LOCATION], "/_clax/v/1/");
    let sets: Vec<String> = r
        .headers()
        .get_all(SET_COOKIE)
        .iter()
        .map(|v| v.to_str().unwrap().to_string())
        .collect();
    assert!(
        sets[0].starts_with("clax_site=") && sets[0].contains("Partitioned"),
        "{sets:?}"
    );
    assert_eq!(sets.len(), 1, "{sets:?}");
    let cookie = sets[0].split(';').next().unwrap();
    let r = raw
        .get(format!("{}/_clax/v/1/", ts.base))
        .header(HOST, ts.site_host(&aid))
        .header(COOKIE, cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
}

#[tokio::test]
async fn a_frame_without_the_sites_cookies_is_told_so_rather_than_sent_to_sign_in() {
    let ts = TestServer::spawn().await;
    let aid = ts
        .publish("Doc", &[("index.html", "<p>secret words")])
        .await["artifact"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let raw = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let port = ts.addr.port();
    let shell_list = format!("[\"http://localhost:{port}\",\"http://127.0.0.1:{port}\"]");
    let get = |path: &str, framed: bool, cookie: Option<&str>| {
        let mut req = raw
            .get(format!("{}{path}", ts.base))
            .header(HOST, ts.site_host(&aid))
            .header("sec-fetch-mode", "navigate")
            .header("sec-fetch-dest", if framed { "iframe" } else { "document" });
        if let Some(c) = cookie {
            req = req.header(COOKIE, c);
        }
        async move { req.send().await.unwrap() }
    };
    // The redemption's redirect to the page, and a code redeemed, with no
    // cookie at all: the browser keeps the frame's cookies from the site.
    for path in [
        "/_clax/v/1/",
        "/_clax/session?code=nope&next=%2F_clax%2Fv%2F1%2F",
    ] {
        let r = get(path, true, None).await;
        assert_eq!(r.status(), 200, "{path}");
        assert_eq!(r.headers()["cache-control"], "no-store", "{path}");
        assert!(r.headers().get(SET_COOKIE).is_none(), "{path}");
        let csp = r.headers()["content-security-policy"]
            .to_str()
            .unwrap()
            .to_string();
        assert!(
            csp.starts_with("default-src 'none'; script-src 'nonce-"),
            "{csp}"
        );
        assert!(
            csp.ends_with(&format!(
                "; frame-ancestors http://localhost:{port} http://127.0.0.1:{port}"
            )),
            "{csp}"
        );
        let html = r.text().await.unwrap();
        assert!(
            html.contains(&format!("const S={shell_list};"))
                && html
                    .contains("for(const o of S)parent.postMessage({type:\"clax:no-cookie\"},o);")
                && html.contains("document.requestStorageAccess"),
            "{html}"
        );
        // A refusal without the viewer's activation shows a button whose
        // press asks again; its style runs under the same nonce as the script.
        let nonce = csp
            .split("'nonce-")
            .nth(1)
            .and_then(|r| r.split('\'').next())
            .unwrap();
        assert!(csp.contains(&format!("style-src 'nonce-{nonce}'")), "{csp}");
        assert!(
            html.contains(&format!("<style nonce=\"{nonce}\">"))
                && html.contains(&format!("<script nonce=\"{nonce}\">"))
                && html.contains("<main hidden>")
                && html.contains("<button type=\"button\">Load the page</button>")
                && html.contains("granted:!1,waiting:!0"),
            "{html}"
        );
        assert!(
            !html.contains("{nonce}") && !html.contains("{list}"),
            "{html}"
        );
        assert!(!html.contains("secret words"), "{html}");
    }
    // A frame that holds the state cookie, and any top-level visit, still
    // go to sign in.
    for (framed, cookie) in [(true, Some("clax_site_state=s")), (false, None)] {
        let r = get("/_clax/v/1/", framed, cookie).await;
        assert_eq!(r.status(), 302, "{framed} {cookie:?}");
        assert!(
            r.headers()[LOCATION]
                .to_str()
                .unwrap()
                .contains("/site-signin?")
        );
    }
}

#[tokio::test]
async fn a_code_minted_for_one_browser_signs_no_other_in() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    // An attacker's code, minted for the attacker's own state, handed to a
    // victim's browser: no state cookie, or the victim's own, redeems it.
    for victim in [None, Some("the-victims-state")] {
        let (_, src) = site
            .code(&owner, &aid, json!({"state": "the-attackers-state"}))
            .await;
        let r = site.redeem_as(&aid, &src, victim).await;
        assert_eq!(r.status(), 302, "{victim:?}");
        let sets: Vec<String> = r
            .headers()
            .get_all(SET_COOKIE)
            .iter()
            .map(|v| v.to_str().unwrap().to_string())
            .collect();
        assert!(
            sets.iter().all(|c| !c.starts_with("clax_site=")),
            "{victim:?}: {sets:?}"
        );
        assert!(
            r.headers()[LOCATION]
                .to_str()
                .unwrap()
                .starts_with(&format!("{}/site-signin?", site.origin))
        );
    }
    // The top-level handshake: the site's redirect sets the state the
    // sign-in binds its code to.
    let r = site
        .raw
        .get(format!("{}/", site.ts.base))
        .header(HOST, site.site_host(&aid))
        .header(ACCEPT, "text/html")
        .send()
        .await
        .unwrap();
    let to = r.headers()[LOCATION].to_str().unwrap().to_string();
    let state = to.rsplit_once("&state=").unwrap().1.to_string();
    let r = site
        .public(
            &owner,
            reqwest::Method::GET,
            &to[to.find("/site-signin").unwrap()..],
        )
        .send()
        .await
        .unwrap();
    let src = r.headers()[LOCATION].to_str().unwrap().to_string();
    assert!(
        site.redeem_as(&aid, &src, Some("another"))
            .await
            .headers()
            .get_all(SET_COOKIE)
            .iter()
            .all(|c| !c.to_str().unwrap().starts_with("clax_site="))
    );
    let r = site
        .public(
            &owner,
            reqwest::Method::GET,
            &to[to.find("/site-signin").unwrap()..],
        )
        .send()
        .await
        .unwrap();
    let src = r.headers()[LOCATION].to_str().unwrap().to_string();
    let r = site.redeem_as(&aid, &src, Some(&state)).await;
    assert!(
        r.headers()[SET_COOKIE]
            .to_str()
            .unwrap()
            .starts_with("clax_site=")
    );
    // /site-signin without a state mints nothing.
    let host = site.site_host(&aid);
    let r = site
        .public(
            &owner,
            reqwest::Method::GET,
            &format!("/site-signin?host={host}&next=%2F"),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 400);
}

#[tokio::test]
async fn removing_a_person_ends_their_site_session_on_the_next_request() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let (sam, sam_pid) = site.member(&owner, "Sam").await;
    let shares = format!("/api/hosted/artifacts/{aid}/shares");
    let (s, v) = site
        .send(
            &owner,
            reqwest::Method::PUT,
            &shares,
            json!({"person": sam_pid, "access": "viewer"}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let (_, src) = site.code(&sam, &aid, json!({})).await;
    let cookie = site.session(&aid, &src).await;
    assert_eq!(site.on_site(&aid, "/", Some(&cookie)).await.status(), 200);
    let (s, v) = site
        .send(
            &owner,
            reqwest::Method::DELETE,
            &format!("/api/people/{sam_pid}"),
            Value::Null,
        )
        .await;
    assert!(s == 200 || s == 204, "{s} {v}");
    assert_eq!(site.on_site(&aid, "/", Some(&cookie)).await.status(), 401);
}

#[tokio::test]
async fn deleting_the_artifact_ends_every_site_session_the_owners_too() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let (_, src) = site.code(&owner, &aid, json!({})).await;
    let cookie = site.session(&aid, &src).await;
    assert_eq!(site.on_site(&aid, "/", Some(&cookie)).await.status(), 200);
    let r = site
        .ts
        .authed(
            site.ts
                .client
                .delete(format!("{}/api/artifacts/{aid}", site.ts.base)),
        )
        .header(HOST, site.public_host())
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success(), "{}", r.status());
    for p in ["/", "/a.css", "/_clax/v/1/"] {
        assert_eq!(
            site.on_site(&aid, p, Some(&cookie)).await.status(),
            401,
            "{p}"
        );
    }
}

#[tokio::test]
async fn a_world_site_is_read_by_anyone_until_it_is_private_again() {
    let site = Site::new().await;
    let aid = site.artifact("Plan").await;
    let id = clax_core::ArtifactId::parse(&aid).unwrap();
    site.ts.store.set_site_open_to_world(&id, true).unwrap();
    let r = site.on_site(&aid, "/a.css", None).await;
    assert_eq!(r.status(), 200);
    // An open site's files are public, revalidated on every request.
    assert_eq!(r.headers()["cache-control"], "public, no-cache");
    let r = site.on_site(&aid, "/_clax/v/1/a.css", None).await;
    assert_eq!(r.headers()["cache-control"], "public, no-cache");
    site.ts.store.set_site_open_to_world(&id, false).unwrap();
    assert_eq!(site.on_site(&aid, "/a.css", None).await.status(), 401);
}

#[tokio::test]
async fn a_private_sites_responses_are_private_to_their_browser() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let form = reqwest::multipart::Form::new().part(
        "file",
        reqwest::multipart::Part::bytes(clax_testkit::FAKE_PNG.to_vec())
            .file_name("a.png")
            .mime_str("image/png")
            .unwrap(),
    );
    let up: Value = site
        .ts
        .authed(
            site.ts
                .client
                .post(format!("{}/api/artifacts/{aid}/assets", site.ts.base)),
        )
        .multipart(form)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let blob = up["url"].as_str().unwrap().to_string();
    let (_, src) = site.code(&owner, &aid, json!({})).await;
    let cookie = site.session(&aid, &src).await;
    for (path, cache) in [
        ("/", "private, no-cache"),
        ("/a.css", "private, no-cache"),
        ("/_clax/v/1/", "private, no-cache"),
        ("/_clax/v/1/a.css", "private, max-age=31536000, immutable"),
        (blob.as_str(), "private, max-age=31536000, immutable"),
    ] {
        let r = site.on_site(&aid, path, Some(&cookie)).await;
        assert_eq!(r.status(), 200, "{path}");
        assert_eq!(r.headers()["cache-control"], cache, "{path}");
        assert!(
            r.headers().get("access-control-allow-origin").is_none(),
            "{path}"
        );
    }
}

impl Site {
    /// `b`'s `PATCH /api/artifacts/<aid> {site_access: v}`.
    async fn site_access(&self, b: &Browser, aid: &str, v: &str) -> (u16, Value) {
        self.send(
            b,
            reqwest::Method::PATCH,
            &format!("/api/artifacts/{aid}"),
            json!({"site_access": v}),
        )
        .await
    }

    /// `b`'s `PATCH /api/artifacts/<aid> {content_security_policy: v}`.
    async fn content_security_policy(&self, b: &Browser, aid: &str, v: &str) -> (u16, Value) {
        self.send(
            b,
            reqwest::Method::PATCH,
            &format!("/api/artifacts/{aid}"),
            json!({"content_security_policy": v}),
        )
        .await
    }

    /// A Clax DB artifact whose `data/guestbook` anyone reads and writes,
    /// with an uploaded asset: its ID and the asset's.
    async fn guestbook(&self) -> (String, String) {
        let r = self
            .ts
            .post_json(
                "/api/artifacts",
                json!({"contract": "clax@1.0",
                    "title": "Guestbook",
                    "capabilities": {"room": {}, "db": {"rules": [
                        {"path": "data/guestbook", "read": "public", "write": "public"}
                    ]}},
                    "files": {"index.html": {"content": "<h1>Guestbook</h1>", "encoding": "utf8"}}
                }),
            )
            .await;
        assert_eq!(r.status(), 201);
        let aid = r.json::<Value>().await.unwrap()["artifact"]["id"]
            .as_str()
            .unwrap()
            .to_string();
        let part = reqwest::multipart::Part::bytes(vec![137, 80, 78, 71])
            .file_name("logo.png")
            .mime_str("image/png")
            .unwrap();
        let r = self
            .ts
            .authed(
                self.ts
                    .client
                    .post(format!("{}/api/artifacts/{aid}/assets", self.ts.base))
                    .multipart(reqwest::multipart::Form::new().part("file", part)),
            )
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 201);
        let asset = r.json::<Value>().await.unwrap()["asset"]["id"]
            .as_str()
            .unwrap()
            .to_string();
        (aid, asset)
    }

    /// A signed-out visitor's room socket on `aid`'s host, from its own
    /// origin.
    async fn visitor_room(
        &self,
        aid: &str,
    ) -> tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>
    {
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        let mut req = format!(
            "{}/_clax/api/room?peer=0123456789abcdef",
            self.ts.base.replacen("http://", "ws://", 1)
        )
        .into_client_request()
        .unwrap();
        let h = req.headers_mut();
        h.insert("host", self.site_host(aid).parse().unwrap());
        h.insert(
            "origin",
            format!("http://{}", self.site_host(aid)).parse().unwrap(),
        );
        tokio_tungstenite::connect_async(req)
            .await
            .expect("upgrade")
            .0
    }

    /// A signed-out visitor's runtime call on `aid`'s host, from its own
    /// origin.
    async fn visitor_api(
        &self,
        aid: &str,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
    ) -> reqwest::Response {
        let mut r = self
            .raw
            .request(method, format!("{}/_clax/api/{path}", self.ts.base))
            .header(HOST, self.site_host(aid))
            .header(ORIGIN, format!("http://{}", self.site_host(aid)));
        if let Some(b) = body {
            r = r.json(&b);
        }
        r.send().await.unwrap()
    }
}

#[tokio::test]
async fn a_world_site_is_served_to_anyone_and_its_page_is_not() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let (aid, _) = site.guestbook().await;
    let (s, v) = site.site_access(&owner, &aid, "world").await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["artifact"]["site_access"], "world");
    let (_, got) = site
        .send(
            &owner,
            reqwest::Method::GET,
            &format!("/api/hosted/artifacts/{aid}/sharing"),
            Value::Null,
        )
        .await;
    assert_eq!(got["site_access"], "world", "{got}");
    assert_eq!(got["site_url"], format!("http://{}/", site.site_host(&aid)));
    assert_eq!(v["site_url"], got["site_url"]);
    let r = site
        .raw
        .get(format!("{}/", site.ts.base))
        .header(HOST, site.site_host(&aid))
        .header(ACCEPT, "text/html")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert!(
        r.headers()[SET_COOKIE]
            .to_str()
            .unwrap()
            .starts_with("clax_visitor=")
    );
    assert!(r.text().await.unwrap().contains("<h1>Guestbook</h1>"));
    // The artifact's page on the public host keeps its own access.
    let r = site
        .public(
            &Browser::default(),
            reqwest::Method::GET,
            &format!("/a/{aid}"),
        )
        .send()
        .await
        .unwrap();
    assert_ne!(r.status(), 200);
    assert!(!r.text().await.unwrap().contains("Guestbook"));
    let (s, _) = site
        .send(
            &Browser::default(),
            reqwest::Method::GET,
            &format!("/api/artifacts/{aid}/threads"),
            Value::Null,
        )
        .await;
    assert!(s == 401 || s == 404, "{s}");
    // Only who manages it opens it: a person it is shared with does not.
    let (sam, sam_pid) = site.member(&owner, "Sam").await;
    let (s, _) = site
        .send(
            &owner,
            reqwest::Method::PUT,
            &format!("/api/hosted/artifacts/{aid}/shares"),
            json!({"person": sam_pid, "access": "viewer"}),
        )
        .await;
    assert_eq!(s, 200);
    let (s, v) = site.site_access(&sam, &aid, "private").await;
    assert!(s == 403, "{s} {v}");
    let (s, v) = site.site_access(&owner, &aid, "everyone").await;
    assert_eq!((s, code_of(&v)), (400, "invalid_argument"));
}

#[tokio::test]
async fn a_world_sites_files_revalidate_on_every_request_and_only_navigations_set_the_cookie() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let (aid, asset) = site.guestbook().await;
    site.site_access(&owner, &aid, "world").await;
    let cc = |r: &reqwest::Response| {
        assert!(r.headers().get("access-control-allow-origin").is_none());
        r.headers()["cache-control"].to_str().unwrap().to_string()
    };
    for (p, want) in [
        ("/", "public, no-cache"),
        // A version's files and the assets revalidate too, never
        // `immutable`: closing the site holds on the next request.
        ("/_clax/v/1/", "public, no-cache"),
        (&format!("/_clax/blob/{asset}") as &str, "public, no-cache"),
    ] {
        let r = site.on_site(&aid, p, None).await;
        assert_eq!(r.status(), 200, "{p}");
        assert!(r.headers().get(SET_COOKIE).is_none(), "{p} sets no cookie");
        assert_eq!(cc(&r), want, "{p}");
    }
    // A navigation sets the cookie, privately.
    let r = site
        .raw
        .get(format!("{}/", site.ts.base))
        .header(HOST, site.site_host(&aid))
        .header(ACCEPT, "text/html")
        .send()
        .await
        .unwrap();
    assert!(r.headers().get(SET_COOKIE).is_some());
    assert_eq!(cc(&r), "private, no-store");
    // So does the runtime's first call; a forged cookie is replaced.
    let r = site
        .raw
        .get(format!("{}/_clax/api/whoami", site.ts.base))
        .header(HOST, site.site_host(&aid))
        .header(COOKIE, "clax_visitor=someone-elses.id")
        .send()
        .await
        .unwrap();
    assert!(
        r.headers()[SET_COOKIE]
            .to_str()
            .unwrap()
            .starts_with("clax_visitor=")
    );
    assert_eq!(cc(&r), "private, no-store");
}

#[tokio::test]
async fn closing_a_world_site_refuses_the_next_visitor_request() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let (aid, asset) = site.guestbook().await;
    site.site_access(&owner, &aid, "world").await;
    let blob = format!("/_clax/blob/{asset}");
    let doc = "docs/data/guestbook/entries/e1";
    assert_eq!(site.on_site(&aid, "/", None).await.status(), 200);
    assert_eq!(site.on_site(&aid, &blob, None).await.status(), 200);
    let r = site
        .visitor_api(
            &aid,
            reqwest::Method::PUT,
            doc,
            Some(json!({"data": {"hi": 1}})),
        )
        .await;
    assert_eq!(r.status(), 200);
    // A visitor's room socket, open while the site is.
    let mut ws = site.visitor_room(&aid).await;
    let welcome = ws.next().await.unwrap().unwrap();
    assert!(welcome.to_text().unwrap().contains("welcome"));
    let (s, v) = site.site_access(&owner, &aid, "private").await;
    assert_eq!((s, &v["artifact"]["site_access"]), (200, &json!("private")));
    let closed = loop {
        match ws.next().await.expect("a frame").expect("readable") {
            tokio_tungstenite::tungstenite::Message::Close(c) => break c.expect("a close frame"),
            _ => continue,
        }
    };
    assert_eq!(
        (u16::from(closed.code), closed.reason.as_str()),
        (4403, "revoked")
    );
    for p in ["/", "/index.html", blob.as_str()] {
        let r = site.on_site(&aid, p, None).await;
        assert!(
            r.status() == 401 || r.status() == 301,
            "{p}: {}",
            r.status()
        );
    }
    for m in [reqwest::Method::GET, reqwest::Method::PUT] {
        let body = (m == reqwest::Method::PUT).then(|| json!({"data": {}}));
        let r = site.visitor_api(&aid, m.clone(), doc, body).await;
        assert_eq!(r.status(), 401, "{m}");
    }
}

#[tokio::test]
async fn the_open_site_link_signs_the_owner_in_on_a_world_site() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let (aid, _) = site.guestbook().await;
    site.site_access(&owner, &aid, "world").await;
    // "Open site" goes through /site-signin, which makes the owner's site
    // session there too.
    let host = site.site_host(&aid);
    let r = site
        .public(
            &owner,
            reqwest::Method::GET,
            &format!("/site-signin?host={host}&next=%2F&state={STATE}"),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 302);
    let to = r.headers()[LOCATION].to_str().unwrap().to_string();
    let cookie = site.session(&aid, &to).await;
    let r = site
        .raw
        .get(format!("{}/_clax/api/whoami", site.ts.base))
        .header(HOST, &host)
        .header(COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert!(
        r.headers().get(SET_COOKIE).is_none(),
        "a holder is no visitor"
    );
    let v: Value = r.json().await.unwrap();
    assert_eq!(
        (v["kind"].as_str(), v["can_edit"].as_bool()),
        (Some("owner"), Some(true)),
        "{v}"
    );
    // Without it, the same site reads them as a visitor.
    let r = site
        .visitor_api(&aid, reqwest::Method::GET, "whoami", None)
        .await;
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["kind"], "visitor");
}

#[tokio::test]
async fn a_world_visitors_runtime_answers_are_never_public() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let (aid, _) = site.guestbook().await;
    let (s, v) = site.site_access(&owner, &aid, "world").await;
    assert_eq!(s, 200, "{v}");
    let put = site
        .visitor_api(
            &aid,
            reqwest::Method::PUT,
            "docs/data/guestbook/entries/hello",
            Some(json!({"data": {"hi": 1}})),
        )
        .await;
    assert_eq!(put.status(), 200);
    let cookie = put.headers()[SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let read = site
        .raw
        .get(format!(
            "{}/_clax/api/docs/data/guestbook/entries/hello",
            site.ts.base
        ))
        .header(HOST, site.site_host(&aid))
        .header(ORIGIN, format!("http://{}", site.site_host(&aid)))
        .header(COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(read.status(), 200);
    let cache = read.headers()["cache-control"].to_str().unwrap();
    assert!(cache.starts_with("private"), "{cache}");
    // A visitor's page, by contrast, is public and varies by Cookie.
    let page = site.on_site(&aid, "/", Some(&cookie)).await;
    assert_eq!(page.headers()["cache-control"], "public, no-cache");
    assert_eq!(page.headers()["vary"], "Cookie");
}

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

impl Site {
    /// An artifact that declares `room`, published by the owner's token.
    async fn room_artifact(&self, title: &str) -> String {
        let r = self
            .ts
            .post_json(
                "/api/artifacts",
                json!({"contract": "clax@1.0",
                    "title": title,
                    "capabilities": {"room": {}},
                    "files": {"index.html": {"content": "<main></main>", "encoding": "utf8"}}
                }),
            )
            .await;
        assert_eq!(r.status(), 201);
        r.json::<Value>().await.unwrap()["artifact"]["id"]
            .as_str()
            .unwrap()
            .to_string()
    }

    /// A room socket under `peer` on `aid`'s site host from its own origin,
    /// with site cookie `cookie` (the `Cookie` header [`Site::session`]
    /// gives), its welcome read.
    async fn holder_room(&self, aid: &str, cookie: &str, peer: &str) -> Ws {
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        let mut req = format!(
            "{}/_clax/api/room?peer={peer}",
            self.ts.base.replacen("http://", "ws://", 1)
        )
        .into_client_request()
        .unwrap();
        let h = req.headers_mut();
        h.insert("host", self.site_host(aid).parse().unwrap());
        h.insert(
            "origin",
            format!("http://{}", self.site_host(aid)).parse().unwrap(),
        );
        h.insert("cookie", cookie.parse().unwrap());
        let mut ws = tokio_tungstenite::connect_async(req)
            .await
            .expect("upgrade")
            .0;
        let welcome = ws.next().await.unwrap().unwrap();
        assert!(welcome.to_text().unwrap().contains("welcome"), "{welcome}");
        ws
    }

    /// `b`'s share of `aid` with person `pid` as a viewer: its ID.
    async fn share(&self, b: &Browser, aid: &str, pid: &str) -> String {
        let (s, v) = self
            .send(
                b,
                reqwest::Method::PUT,
                &format!("/api/hosted/artifacts/{aid}/shares"),
                json!({"person": pid, "access": "viewer"}),
            )
            .await;
        assert_eq!(s, 200, "{v}");
        v["share"]["id"].as_str().unwrap().to_string()
    }

    /// A site session of `b` on `aid`: the `Cookie` header that carries it.
    async fn site_cookie(&self, b: &Browser, aid: &str) -> String {
        let (s, src) = self.code(b, aid, json!({})).await;
        assert_eq!(s, 200);
        self.session(aid, &src).await
    }
}

/// The close `ws` ends with, skipping the frames before it.
async fn closed(ws: &mut Ws) -> (u16, String) {
    loop {
        match ws.next().await.expect("a frame").expect("readable") {
            tokio_tungstenite::tungstenite::Message::Close(c) => {
                let c = c.expect("a close frame");
                return (u16::from(c.code), c.reason.to_string());
            }
            _ => continue,
        }
    }
}

/// That `ws` is still open: a join it sends is acked. The daemon acts on
/// every event published before a socket's message ahead of the message,
/// so an ack here means the changes made before it left the socket open.
async fn stays_open(ws: &mut Ws) {
    use futures::SinkExt;
    use tokio_tungstenite::tungstenite::Message;
    ws.send(Message::Text(
        json!({"t": "join", "id": 7, "room": "probe"})
            .to_string()
            .into(),
    ))
    .await
    .expect("sent");
    loop {
        match ws.next().await.expect("a frame").expect("readable") {
            Message::Text(t) => {
                let v: Value = serde_json::from_str(t.as_str()).unwrap();
                if v["t"] == "ack" && v["id"] == 7 {
                    return;
                }
            }
            Message::Close(c) => panic!("closed: {c:?}"),
            _ => continue,
        }
    }
}

const REVOKED: (u16, &str) = (4403, "revoked");

#[tokio::test]
async fn removing_a_share_closes_the_holders_room_socket_and_no_one_elses() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.room_artifact("Board").await;
    let (sam, sam_pid) = site.member(&owner, "Sam").await;
    let share = site.share(&owner, &aid, &sam_pid).await;
    let sam_cookie = site.site_cookie(&sam, &aid).await;
    let mut sams = site
        .holder_room(&aid, &sam_cookie, "000000000000000s")
        .await;
    let owner_cookie = site.site_cookie(&owner, &aid).await;
    let mut owners = site
        .holder_room(&aid, &owner_cookie, "000000000000000o")
        .await;
    let (s, _) = site
        .send(
            &owner,
            reqwest::Method::DELETE,
            &format!("/api/hosted/artifacts/{aid}/shares/{share}"),
            Value::Null,
        )
        .await;
    assert_eq!(s, 200);
    let (code, reason) = closed(&mut sams).await;
    assert_eq!((code, reason.as_str()), REVOKED);
    stays_open(&mut owners).await;
}

/// A room socket opened on the public host with a hosted browser session
/// is checked again as a site holder's is: removing the share closes it,
/// signing the browser out closes the owner's.
#[tokio::test]
async fn a_public_host_room_socket_closes_when_its_session_stops_reading() {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.room_artifact("Board").await;
    let (sam, sam_pid) = site.member(&owner, "Sam").await;
    let share = site.share(&owner, &aid, &sam_pid).await;
    let public_room = |b: &Browser, peer: &str| {
        let mut req = format!(
            "{}/api/artifacts/{aid}/room?peer={peer}",
            site.ts.base.replacen("http://", "ws://", 1)
        )
        .into_client_request()
        .unwrap();
        let h = req.headers_mut();
        h.insert("host", site.public_host().parse().unwrap());
        h.insert("origin", site.origin.parse().unwrap());
        h.insert(
            "cookie",
            format!("clax_session={}", b.cookie.as_ref().unwrap())
                .parse()
                .unwrap(),
        );
        async move {
            let mut ws = tokio_tungstenite::connect_async(req)
                .await
                .expect("upgrade")
                .0;
            let welcome = ws.next().await.unwrap().unwrap();
            assert!(welcome.to_text().unwrap().contains("welcome"), "{welcome}");
            ws
        }
    };
    let mut sams = public_room(&sam, "000000000000000s").await;
    let mut owners = public_room(&owner, "000000000000000o").await;
    let (s, _) = site
        .send(
            &owner,
            reqwest::Method::DELETE,
            &format!("/api/hosted/artifacts/{aid}/shares/{share}"),
            Value::Null,
        )
        .await;
    assert_eq!(s, 200);
    let (code, reason) = closed(&mut sams).await;
    assert_eq!((code, reason.as_str()), REVOKED);
    stays_open(&mut owners).await;
    let (s, _) = site
        .send(
            &owner,
            reqwest::Method::POST,
            "/api/hosted/signout",
            json!({}),
        )
        .await;
    assert_eq!(s, 204);
    let (code, reason) = closed(&mut owners).await;
    assert_eq!((code, reason.as_str()), REVOKED);
}

#[tokio::test]
async fn turning_the_link_off_closes_a_link_viewers_room_socket() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.room_artifact("Board").await;
    let link = format!("/api/hosted/artifacts/{aid}/link");
    let set = |access: Value| {
        site.send(
            &owner,
            reqwest::Method::PUT,
            &link,
            json!({"access": access}),
        )
    };
    let (s, v) = set(json!("viewer")).await;
    assert_eq!(s, 200, "{v}");
    let viewer_cookie = site.site_cookie(&Browser::default(), &aid).await;
    let mut viewers = site
        .holder_room(&aid, &viewer_cookie, "000000000000000l")
        .await;
    let owner_cookie = site.site_cookie(&owner, &aid).await;
    let mut owners = site
        .holder_room(&aid, &owner_cookie, "000000000000000o")
        .await;
    // A change that keeps the link leaves the link viewer's socket open.
    assert_eq!(set(json!("commenter")).await.0, 200);
    stays_open(&mut viewers).await;
    assert_eq!(set(Value::Null).await.0, 200);
    let (code, reason) = closed(&mut viewers).await;
    assert_eq!((code, reason.as_str()), REVOKED);
    stays_open(&mut owners).await;
}

#[tokio::test]
async fn signing_out_closes_the_room_sockets_of_the_browsers_site_sessions() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.room_artifact("Board").await;
    let (sam, sam_pid) = site.member(&owner, "Sam").await;
    site.share(&owner, &aid, &sam_pid).await;
    let sam_cookie = site.site_cookie(&sam, &aid).await;
    let mut sams = site
        .holder_room(&aid, &sam_cookie, "000000000000000s")
        .await;
    let owner_cookie = site.site_cookie(&owner, &aid).await;
    let mut owners = site
        .holder_room(&aid, &owner_cookie, "000000000000000o")
        .await;
    let (s, _) = site
        .send(
            &owner,
            reqwest::Method::POST,
            "/api/hosted/signout",
            json!({}),
        )
        .await;
    assert_eq!(s, 204);
    let (code, reason) = closed(&mut owners).await;
    assert_eq!((code, reason.as_str()), REVOKED);
    stays_open(&mut sams).await;
}

#[tokio::test]
async fn removing_a_person_closes_their_room_socket() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.room_artifact("Board").await;
    let (sam, sam_pid) = site.member(&owner, "Sam").await;
    site.share(&owner, &aid, &sam_pid).await;
    let sam_cookie = site.site_cookie(&sam, &aid).await;
    let mut sams = site
        .holder_room(&aid, &sam_cookie, "000000000000000s")
        .await;
    let owner_cookie = site.site_cookie(&owner, &aid).await;
    let mut owners = site
        .holder_room(&aid, &owner_cookie, "000000000000000o")
        .await;
    let (s, v) = site
        .send(
            &owner,
            reqwest::Method::DELETE,
            &format!("/api/people/{sam_pid}"),
            Value::Null,
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let (code, reason) = closed(&mut sams).await;
    assert_eq!((code, reason.as_str()), REVOKED);
    stays_open(&mut owners).await;
}

/// Narrowing a person's rights takes away what their old rights let them
/// read: their room socket on its site closes. (On a hosted Clax an invite
/// makes a new person only; a person's rights change in People.)
#[tokio::test]
async fn narrowing_a_persons_rights_closes_their_room_socket() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.room_artifact("Board").await;
    let (sam, sam_pid) = site.member(&owner, "Sam").await;
    let rights_at = format!("/api/people/{sam_pid}/rights");
    let set_rights = |rights: Value| {
        site.send(
            &owner,
            reqwest::Method::PUT,
            &rights_at,
            json!({"rights": rights}),
        )
    };
    let reads = json!({"type": "clax-artifacts", "actions": ["read"], "locations": ["*"]});
    let (s, v) = set_rights(json!([reads])).await;
    assert_eq!(s, 200, "{v}");
    let sam_cookie = site.site_cookie(&sam, &aid).await;
    let mut sams = site
        .holder_room(&aid, &sam_cookie, "000000000000000s")
        .await;
    let owner_cookie = site.site_cookie(&owner, &aid).await;
    let mut owners = site
        .holder_room(&aid, &owner_cookie, "000000000000000o")
        .await;
    let (s, v) = set_rights(json!([])).await;
    assert_eq!(s, 200, "{v}");
    let (code, reason) = closed(&mut sams).await;
    assert_eq!((code, reason.as_str()), REVOKED);
    stays_open(&mut owners).await;
}

/// On a hosted Clax a person reads a site only from a browser that redeemed
/// their invite (or signed in another way that keeps them a person), so
/// revoking that invite afterwards changes nothing: the invite is used, the
/// person stays one, and the room socket the revocation has checked again
/// stays open.
#[tokio::test]
async fn revoking_a_redeemed_invite_leaves_its_persons_room_socket_open() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.room_artifact("Board").await;
    let (sam, sam_pid) = site.member(&owner, "Sam").await;
    site.share(&owner, &aid, &sam_pid).await;
    let sam_cookie = site.site_cookie(&sam, &aid).await;
    let mut sams = site
        .holder_room(&aid, &sam_cookie, "000000000000000s")
        .await;
    let (s, v) = site
        .send(
            &owner,
            reqwest::Method::GET,
            "/api/people/invites",
            Value::Null,
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let invites = v["invites"].as_array().unwrap();
    let sams_invite = invites
        .iter()
        .find(|i| i["person"]["public_id"] == sam_pid.as_str())
        .unwrap_or_else(|| panic!("{v}"));
    let (s, v) = site
        .send(
            &owner,
            reqwest::Method::DELETE,
            &format!(
                "/api/people/invites/{}",
                sams_invite["id"].as_str().unwrap()
            ),
            Value::Null,
        )
        .await;
    assert_eq!(s, 200, "{v}");
    assert!(v["invite"]["used_at"].is_string(), "{v}");
    assert!(
        v["invite"]["revoked_at"].is_null(),
        "used, so unchanged: {v}"
    );
    stays_open(&mut sams).await;
}

/// A site room socket in use renews its site session, so it outlives the
/// session's hour counted from its opening: an unrelated access change
/// past that hour leaves it open, while one opened as long ago and unused
/// since closes; the holder losing the right still closes it.
#[tokio::test]
async fn a_site_room_socket_in_use_outlives_its_sessions_first_hour() {
    use clax_store::site_sessions::{SITE_SESSION_RENEW_SECS, SITE_SESSION_TTL_SECS};
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.room_artifact("Board").await;
    let (sam, sam_pid) = site.member(&owner, "Sam").await;
    let (mia, _) = site.member(&owner, "Mia").await;
    let share = site.share(&owner, &aid, &sam_pid).await;
    let sam_cookie = site.site_cookie(&sam, &aid).await;
    let mut sams = site
        .holder_room(&aid, &sam_cookie, "000000000000000s")
        .await;
    let owner_cookie = site.site_cookie(&owner, &aid).await;
    let mut owners = site
        .holder_room(&aid, &owner_cookie, "000000000000000o")
        .await;
    // Sam's page sends messages through the hour; the owner's sends none.
    for _ in 0..(SITE_SESSION_TTL_SECS / SITE_SESSION_RENEW_SECS) {
        site.clock.advance(SITE_SESSION_RENEW_SECS);
        stays_open(&mut sams).await;
    }
    site.clock.advance(SITE_SESSION_RENEW_SECS);
    // Someone else signing out asks every holder's socket to be checked.
    let (s, _) = site
        .send(
            &mia,
            reqwest::Method::POST,
            "/api/hosted/signout",
            json!({}),
        )
        .await;
    assert_eq!(s, 204);
    stays_open(&mut sams).await;
    let (code, reason) = closed(&mut owners).await;
    assert_eq!(
        (code, reason.as_str()),
        REVOKED,
        "the unused session expired"
    );
    let (s, _) = site
        .send(
            &owner,
            reqwest::Method::DELETE,
            &format!("/api/hosted/artifacts/{aid}/shares/{share}"),
            Value::Null,
        )
        .await;
    assert_eq!(s, 200);
    let (code, reason) = closed(&mut sams).await;
    assert_eq!((code, reason.as_str()), REVOKED);
}

/// A site's room socket as a Durable Object holds it
/// (`clax_server::routes::room::RoomSocket`, reopened after a wake by
/// `room::reopen` from the site credentials its attachment keeps): it
/// reopens as its holder while they read the artifact, and asks to be
/// checked again when who may read changes, after which it neither stays
/// nor reopens.
#[tokio::test]
async fn a_kept_site_room_socket_reopens_as_its_holder_while_they_read() {
    use clax_http::identity::SocketCredentials;
    use clax_http::site_access::SiteCredentials;
    use clax_server::routes::room::{self, RoomStep};
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.room_artifact("Board").await;
    let (sam, sam_pid) = site.member(&owner, "Sam").await;
    let share = site.share(&owner, &aid, &sam_pid).await;
    let kept = |cookie: &str| {
        let value = cookie.split_once('=').unwrap().1;
        SiteCredentials::Session(clax_core::secret::sha256_hex(value))
    };
    let sams = kept(&site.site_cookie(&sam, &aid).await);
    let owners = kept(&site.site_cookie(&owner, &aid).await);
    let s = &site.ts.state;
    // What the site API's room route keeps beside them: no hosted session
    // and no viewer cookie (the owner's would carry the token's tag).
    let none = SocketCredentials::default();
    let Some(Ok((mut sam_room, first))) =
        room::reopen(s, &aid, "000000000000000s", &[], &none, Some(&sams)).await
    else {
        panic!("Sam's socket reopens");
    };
    assert!(first[0].contains("welcome"), "{first:?}");
    assert_eq!(sam_room.site(), Some(&sams));
    let Some(Ok((mut owner_room, _))) =
        room::reopen(s, &aid, "000000000000000o", &[], &none, Some(&owners)).await
    else {
        panic!("the owner's socket reopens");
    };
    // A session that is not one, or another artifact's, reopens nothing.
    let other = site.room_artifact("Other").await;
    let forged = SiteCredentials::Session("0".repeat(64));
    for (a, c) in [(&aid, &forged), (&other, &sams)] {
        assert!(
            room::reopen(s, a, "000000000000000f", &[], &none, Some(c))
                .await
                .is_none()
        );
    }
    let (st, _) = site
        .send(
            &owner,
            reqwest::Method::DELETE,
            &format!("/api/hosted/artifacts/{aid}/shares/{share}"),
            Value::Null,
        )
        .await;
    assert_eq!(st, 200);
    let recheck = |steps: Vec<RoomStep>| {
        steps.into_iter().find_map(|s| match s {
            RoomStep::Recheck(c) => Some(c),
            _ => None,
        })
    };
    let sam_check = recheck(sam_room.drain()).expect("Sam's socket asks to be checked");
    assert!(!sam_check.stays(s).await, "Sam no longer reads it");
    let owner_check = recheck(owner_room.drain()).expect("the owner's socket asks too");
    assert!(owner_check.stays(s).await, "the owner still reads it");
    assert!(
        room::reopen(s, &aid, "000000000000000s", &[], &none, Some(&sams))
            .await
            .is_none(),
        "after a wake Sam's socket stays closed"
    );
}

#[tokio::test]
async fn a_kept_visitor_room_socket_reopens_while_the_site_is_open_to_the_world() {
    use clax_http::identity::SocketCredentials;
    use clax_http::site_access::SiteCredentials;
    use clax_server::routes::room::{self, RoomStep};
    let site = Site::new().await;
    let owner = site.owner().await;
    let (aid, _) = site.guestbook().await;
    site.site_access(&owner, &aid, "world").await;
    let me: Value = site
        .visitor_api(&aid, reqwest::Method::GET, "whoami", None)
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(me["kind"], "visitor", "{me}");
    let kept = SiteCredentials::Visitor(me["id"].as_str().unwrap().to_string());
    let s = &site.ts.state;
    let none = SocketCredentials::default();
    let Some(Ok((mut socket, _))) =
        room::reopen(s, &aid, "000000000000000v", &[], &none, Some(&kept)).await
    else {
        panic!("the visitor's socket reopens");
    };
    // Who may read changing elsewhere asks nothing of a visitor's socket.
    let (sam, _) = site.member(&owner, "Sam").await;
    let (st, _) = site
        .send(
            &sam,
            reqwest::Method::POST,
            "/api/hosted/signout",
            json!({}),
        )
        .await;
    assert_eq!(st, 204);
    assert!(
        !socket
            .drain()
            .iter()
            .any(|s| matches!(s, RoomStep::Recheck(_) | RoomStep::Close(..)))
    );
    site.site_access(&owner, &aid, "private").await;
    assert!(socket.drain().contains(&RoomStep::Close(4403, "revoked")));
    assert!(
        room::reopen(s, &aid, "000000000000000v", &[], &none, Some(&kept))
            .await
            .is_none(),
        "closed to the world, it reopens no visitor's socket"
    );
}

// The reach rule on a hosted Clax: the owner is a person with extra powers,
// never universal access, so another person's site opens to them only as
// the artifacts shared with them, or open by their link, do.

impl Site {
    /// An artifact person `b` starts in their browser (the gallery's New):
    /// theirs, beyond the owner's reach.
    async fn made_by(&self, b: &Browser, title: &str) -> String {
        let (s, v) = self
            .send(
                b,
                reqwest::Method::POST,
                "/api/artifacts:new",
                json!({"title": title, "brief": "x"}),
            )
            .await;
        assert_eq!(s, 201, "{v}");
        v["artifact"]["id"].as_str().unwrap().to_string()
    }

    /// `b`'s public ID.
    async fn pid(&self, b: &Browser) -> String {
        let (_, me) = self
            .send(b, reqwest::Method::GET, "/api/hosted/me", Value::Null)
            .await;
        me["person"]["public_id"].as_str().unwrap().to_string()
    }

    /// A site API request on `aid`'s host from its own origin, with site
    /// cookie `cookie`.
    async fn site_api(
        &self,
        aid: &str,
        cookie: &str,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
    ) -> (u16, Value) {
        let mut r = self
            .raw
            .request(method, format!("{}/_clax/api/{path}", self.ts.base))
            .header(HOST, self.site_host(aid))
            .header(ORIGIN, format!("http://{}", self.site_host(aid)))
            .header(COOKIE, cookie);
        if let Some(b) = body {
            r = r.json(&b);
        }
        let res = r.send().await.unwrap();
        let s = res.status().as_u16();
        (s, res.json().await.unwrap_or(Value::Null))
    }
}

#[tokio::test]
async fn the_owner_signs_in_to_no_site_of_another_persons_page() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let (mia, _) = site.member(&owner, "Mia").await;
    let mias = site.made_by(&mia, "Mia's plan").await;
    // Mia signs in to her own site.
    let (s, _) = site.code(&mia, &mias, json!({})).await;
    assert_eq!(s, 200);
    // The owner's browser and the owner's token mint no code for it.
    let (s, _) = site.code(&owner, &mias, json!({})).await;
    assert_eq!(s, 404);
    let r = site
        .ts
        .authed(
            site.ts
                .client
                .post(format!("{}/api/artifacts/{mias}/site-code", site.ts.base)),
        )
        .header(HOST, site.public_host())
        .header(ORIGIN, &site.origin)
        .json(&json!({"state": STATE}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 404);
    // A top-level visit is sent to the page, which is not there for them.
    let host = site.site_host(&mias);
    let r = site
        .public(
            &owner,
            reqwest::Method::GET,
            &format!("/site-signin?host={host}&next=%2F&state={STATE}"),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 302);
    assert_eq!(r.headers()[LOCATION], format!("/a/{mias}"));
    let r = site
        .public(&owner, reqwest::Method::GET, &format!("/a/{mias}"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 404);
    // And the site itself serves the owner nothing.
    assert_eq!(site.on_site(&mias, "/", None).await.status(), 401);
}

#[tokio::test]
async fn a_page_shared_with_the_owner_opens_on_its_site_at_the_shares_level_alone() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let owner_pid = site.pid(&owner).await;
    let (mia, _) = site.member(&owner, "Mia").await;
    let mias = site.made_by(&mia, "Mia's plan").await;
    let shares = format!("/api/hosted/artifacts/{mias}/shares");
    let (s, v) = site
        .send(
            &mia,
            reqwest::Method::PUT,
            &shares,
            json!({"person": owner_pid, "access": "viewer"}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let share = v["share"]["id"].as_str().unwrap().to_string();
    let cookie = site.site_cookie(&owner, &mias).await;
    assert_eq!(site.on_site(&mias, "/", Some(&cookie)).await.status(), 200);
    // The owner reads as a viewer of Mia's page, never as its admin.
    let (s, v) = site
        .site_api(&mias, &cookie, reqwest::Method::GET, "whoami", None)
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["kind"], "owner", "{v}");
    assert_ne!(v["level"], "admin", "{v}");
    assert_eq!(v["can_edit"], false, "{v}");
    // A viewer uploads nothing to it.
    let form = reqwest::multipart::Form::new().part(
        "file",
        reqwest::multipart::Part::bytes(clax_testkit::FAKE_PNG.to_vec())
            .file_name("a.png")
            .mime_str("image/png")
            .unwrap(),
    );
    let r = site
        .raw
        .post(format!("{}/_clax/api/assets", site.ts.base))
        .header(HOST, site.site_host(&mias))
        .header(ORIGIN, format!("http://{}", site.site_host(&mias)))
        .header(COOKIE, &cookie)
        .multipart(form)
        .send()
        .await
        .unwrap();
    let status = r.status().as_u16();
    assert!(
        status == 403 || status == 404,
        "upload: {status} {}",
        r.text().await.unwrap()
    );
    let (_, assets) = site
        .send(
            &mia,
            reqwest::Method::GET,
            &format!("/api/artifacts/{mias}/assets"),
            Value::Null,
        )
        .await;
    assert_eq!(assets["assets"], json!([]), "{assets}");
    // Once Mia ends the share, the owner's next request is refused.
    let (s, _) = site
        .send(
            &mia,
            reqwest::Method::DELETE,
            &format!("{shares}/{share}"),
            Value::Null,
        )
        .await;
    assert!(s == 200 || s == 204, "{s}");
    assert_eq!(site.on_site(&mias, "/", Some(&cookie)).await.status(), 401);
}

#[tokio::test]
async fn only_its_maker_opens_a_persons_site_to_the_world_and_revoking_them_takes_it_down() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let owner_pid = site.pid(&owner).await;
    let (mia, mia_pid) = site.member(&owner, "Mia").await;
    let mias = site.made_by(&mia, "Mia's plan").await;
    // Out of the owner's reach, it is not there for them to open.
    let (s, v) = site.site_access(&owner, &mias, "world").await;
    assert_eq!(s, 404, "{v}");
    // Shared with the owner to edit, it is still Mia's to manage.
    let (s, v) = site
        .send(
            &mia,
            reqwest::Method::PUT,
            &format!("/api/hosted/artifacts/{mias}/shares"),
            json!({"person": owner_pid, "access": "editor"}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let (s, v) = site.site_access(&owner, &mias, "world").await;
    assert_eq!((s, code_of(&v)), (403, "admin_only"), "{v}");
    assert_eq!(site.on_site(&mias, "/", None).await.status(), 401);
    // Mia opens it, and anyone reads it: her choice, no leak.
    let (s, v) = site.site_access(&mia, &mias, "world").await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(site.on_site(&mias, "/", None).await.status(), 200);
    // Revoking Mia takes her pages down, her world site too, until she is
    // reinstated.
    let (s, v) = site
        .send(
            &owner,
            reqwest::Method::DELETE,
            &format!("/api/people/{mia_pid}"),
            Value::Null,
        )
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(site.on_site(&mias, "/", None).await.status(), 401);
    let (s, v) = site
        .send(
            &owner,
            reqwest::Method::POST,
            &format!("/api/people/{mia_pid}/reinstate"),
            json!({}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(site.on_site(&mias, "/", None).await.status(), 200);
}

#[tokio::test]
async fn only_its_maker_serves_a_persons_site_unrestricted() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let owner_pid = site.pid(&owner).await;
    let (mia, _) = site.member(&owner, "Mia").await;
    let mias = site.made_by(&mia, "Mia's plan").await;
    // Shared with the owner to edit, it is still Mia's to manage.
    let (s, v) = site
        .send(
            &mia,
            reqwest::Method::PUT,
            &format!("/api/hosted/artifacts/{mias}/shares"),
            json!({"person": owner_pid, "access": "editor"}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    for v in ["unrestricted", "self"] {
        let (s, body) = site.content_security_policy(&owner, &mias, v).await;
        assert_eq!((s, code_of(&body)), (403, "admin_only"), "{v}: {body}");
    }
    let aid = clax_core::ArtifactId::parse(&mias).unwrap();
    assert_eq!(
        site.ts.store.content_security_policy(&aid).unwrap(),
        clax_store::site_sessions::ContentSecurityPolicy::SelfOnly
    );
    // Mia, its maker, serves it unrestricted, from her browser, and returns
    // it to `self`.
    let (s, v) = site
        .content_security_policy(&mia, &mias, "unrestricted")
        .await;
    assert_eq!(
        (s, &v["artifact"]["content_security_policy"]),
        (200, &json!("unrestricted")),
        "{v}"
    );
    let (s, v) = site.content_security_policy(&owner, &mias, "self").await;
    assert_eq!((s, code_of(&v)), (403, "admin_only"), "{v}");
    let (s, v) = site.content_security_policy(&mia, &mias, "self").await;
    assert_eq!(
        (s, &v["artifact"]["content_security_policy"]),
        (200, &json!("self")),
        "{v}"
    );
}

#[tokio::test]
async fn revoking_a_person_closes_their_world_sites_visitor_sockets() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let (mia, mia_pid) = site.member(&owner, "Mia").await;
    let board = site.room_artifact("Board").await;
    let (mias, _) = site
        .ts
        .store
        .fork_artifact_async(
            &clax_core::audit::AuditCtx::DAEMON,
            &clax_core::ArtifactId::parse(&board).unwrap(),
            None,
            Some(&mia_pid),
            None,
        )
        .await
        .unwrap();
    let mias = mias.id;
    let (s, v) = site.site_access(&mia, &mias, "world").await;
    assert_eq!(s, 200, "{v}");
    let mut visitor = site.visitor_room(&mias).await;
    let welcome = visitor.next().await.unwrap().unwrap();
    assert!(welcome.to_text().unwrap().contains("welcome"), "{welcome}");
    let (s, v) = site
        .send(
            &owner,
            reqwest::Method::DELETE,
            &format!("/api/people/{mia_pid}"),
            Value::Null,
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let (code, reason) = closed(&mut visitor).await;
    assert_eq!((code, reason.as_str()), REVOKED);
}

/// What a router answers a site request: its status, the headers that
/// decide how the answer is used (`Content-Type`,
/// `Content-Security-Policy`, every one, `Cache-Control`, `ETag`), and its
/// body.
type Answer = (u16, Vec<Option<String>>, Vec<u8>);

/// `GET path` on `aid`'s site host, handed to `router` directly as from
/// this machine, with `cookie`, from the site's own origin.
async fn answer_of(
    site: &Site,
    router: &axum::Router,
    aid: &str,
    path: &str,
    cookie: &str,
) -> Answer {
    use tower::ServiceExt as _;
    let host = site.site_host(aid);
    let req = axum::http::Request::get(path)
        .header("host", &host)
        .header("origin", format!("http://{host}"))
        .header("cookie", cookie)
        .extension(axum::extract::ConnectInfo(clax_http::auth::Conn {
            peer: std::net::SocketAddr::from(([127, 0, 0, 1], 50_000)),
            local: site.ts.addr,
        }))
        .body(axum::body::Body::empty())
        .unwrap();
    let res = router.clone().oneshot(req).await.unwrap();
    let h = res.headers();
    let one = |n: &str| h.get(n).map(|v| v.to_str().unwrap().to_string());
    let csp: Vec<String> = h
        .get_all("content-security-policy")
        .iter()
        .map(|v| v.to_str().unwrap().to_string())
        .collect();
    let headers = vec![
        one("content-type"),
        Some(csp.join("\n")),
        one("cache-control"),
        one("etag"),
    ];
    let status = res.status().as_u16();
    let body = axum::body::to_bytes(res.into_body(), 64 << 20)
        .await
        .unwrap()
        .to_vec();
    (status, headers, body)
}

/// A site session of `holder` on `aid`, its code minted in `store` bound
/// to browser session `browser` and redeemed through `router`: the `Cookie`
/// header that carries it.
async fn session_via(
    site: &Site,
    router: &axum::Router,
    store: &clax_store::Store,
    aid: &str,
    holder: &clax_store::site_sessions::Holder,
    browser: &str,
) -> String {
    use tower::ServiceExt as _;
    let id = clax_core::ArtifactId::parse(aid).unwrap();
    let code = store
        .site_code_mint(&id, holder, Some(browser), false, STATE)
        .unwrap();
    let req = axum::http::Request::get(format!("/_clax/session?code={code}&next=/"))
        .header("host", site.site_host(aid))
        .header("cookie", format!("clax_site_state={STATE}"))
        .body(axum::body::Body::empty())
        .unwrap();
    let res = router.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), 302);
    let c = res.headers()["set-cookie"].to_str().unwrap();
    assert!(c.starts_with("clax_site="), "{c}");
    c.split(';').next().unwrap().to_string()
}

/// An artifact's site rows copied to a fresh store
/// (`clax_store::Store::export_clax`, `export_holder`, `import_clax`): a
/// router over the copy answers the artifact's site as one over the
/// original does, and once the source stops letting its holder in, so does
/// the copy after the next import. The copy shares the original's content
/// store; the two routers share every other part of their state.
#[tokio::test]
async fn a_copy_of_an_artifacts_site_rows_answers_its_site_as_the_original() {
    use clax_store::site_sessions::Holder;
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let id = clax_core::ArtifactId::parse(&aid).unwrap();
    let r = site
        .ts
        .authed(
            site.ts
                .client
                .post(format!("{}/api/artifacts/{aid}/versions", site.ts.base)),
        )
        .json(&json!({"if_version": 1, "files": {
            "index.html": {"content": "<h1>Plan, again</h1>", "encoding": "utf8"},
            "b.js": {"content": "let b;", "encoding": "utf8"},
        }}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 201, "{}", r.text().await.unwrap());
    let asset = site
        .ts
        .upload_asset(&aid, "notes.txt", "text/plain", b"notes".to_vec())
        .await["asset"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (sam, sam_pid) = site.member(&owner, "Sam").await;
    let share = site.share(&owner, &aid, &sam_pid).await;
    let a = site.ts.store.clone();
    a.set_link_access(
        &clax_core::audit::AuditCtx::DAEMON,
        &aid,
        Some(clax_store::hosted::LinkAccess::Viewer),
    )
    .unwrap();
    let holder = Holder::Person(sam_pid.clone());
    let browser = clax_core::secret::sha256_hex(sam.cookie.as_deref().unwrap());

    let dir = tempfile::tempdir().unwrap();
    let b = Arc::new(
        clax_store::Store::open_with_clock(
            &clax_core::Home::at(dir.path().join("ax")),
            site.clock.clone(),
        )
        .unwrap()
        .with_content(a.content().clone()),
    );
    let copy = |b: &clax_store::Store| {
        b.import_clax(&a.export_clax(&id).unwrap()).unwrap();
        b.import_clax(&a.export_holder(&holder, Some(&browser)).unwrap())
            .unwrap();
    };
    copy(&b);
    let over_a = clax_server::router::build_router(site.ts.state.clone());
    let over_b = {
        let mut s = site.ts.state.clone();
        s.store = b.clone();
        s.wrap_cache = Arc::new(clax_http::wrap_cache::WrapCache::new(
            clax_http::wrap_cache::DEFAULT_MAX_BYTES,
        ));
        clax_server::router::build_router(s)
    };
    let in_a = session_via(&site, &over_a, &a, &aid, &holder, &browser).await;
    let in_b = session_via(&site, &over_b, &b, &aid, &holder, &browser).await;
    let paths = [
        "/".to_string(),
        "/a.css".to_string(),
        "/_clax/v/1/".to_string(),
        "/_clax/v/1/a.css".to_string(),
        format!("/_clax/blob/{asset}"),
        "/_clax/api/artifact".to_string(),
        "/_clax/api/whoami".to_string(),
    ];
    let same = |when: &'static str, status: u16| {
        let (site, over_a, over_b, in_a, in_b, paths) =
            (&site, &over_a, &over_b, &in_a, &in_b, &paths);
        let aid = aid.clone();
        async move {
            for p in paths {
                let from_a = answer_of(site, over_a, &aid, p, in_a).await;
                let from_b = answer_of(site, over_b, &aid, p, in_b).await;
                assert_eq!(from_a.0, status, "{when}: {p} over the original");
                assert_eq!((from_b.0, &from_b.1), (from_a.0, &from_a.1), "{when}: {p}");
                assert!(
                    from_b.2 == from_a.2,
                    "{when}: {p}: {} != {}",
                    String::from_utf8_lossy(&from_b.2),
                    String::from_utf8_lossy(&from_a.2)
                );
            }
        }
    };
    same("shared and open by link", 200).await;
    // Without the share Sam reads by the link alone: the same.
    let (s, _) = site
        .send(
            &owner,
            reqwest::Method::DELETE,
            &format!("/api/hosted/artifacts/{aid}/shares/{share}"),
            Value::Null,
        )
        .await;
    assert!(s == 200 || s == 204, "{s}");
    copy(&b);
    same("open by link", 200).await;
    // Without the link either, both refuse him alike.
    a.set_link_access(&clax_core::audit::AuditCtx::DAEMON, &aid, None)
        .unwrap();
    copy(&b);
    same("neither", 401).await;
}

/// The sites of a hosted daemon served by each artifact's own server, as
/// the Worker serves them: every copy handed off is taken in by one server
/// over a store of its own ([`ObjectSites::clax`], set once the daemon is
/// up), and recorded with whether the artifact's app data had moved by
/// then.
#[derive(Default)]
struct ObjectSites {
    dir: std::sync::OnceLock<tempfile::TempDir>,
    instance: std::sync::OnceLock<Arc<clax_store::Store>>,
    clax: std::sync::OnceLock<clax_http::state::AppState>,
    /// The instance owner's token, which no copy may carry.
    owner_token: std::sync::OnceLock<String>,
    sent: std::sync::Mutex<Vec<(clax_http::site_host::SiteCopy, bool)>>,
    erased: std::sync::Mutex<Vec<String>>,
    /// The clax's way to the instance.
    handing: std::sync::OnceLock<Arc<Handing>>,
    /// How many sends from now fail, unsent.
    failing: std::sync::atomic::AtomicUsize,
    /// Whether a copy taken in calls the instance back before its send
    /// answers, as a clax's object re-checking a room socket opened with a
    /// hosted session does (`Handing`'s `session_reads`, which flushes as
    /// the Worker's instance does after every call from a clax).
    call_back: std::sync::atomic::AtomicBool,
    /// Runs once, while the next copy is taken in and before any call
    /// back: another request's change landing meanwhile.
    during: std::sync::Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// Whether a send never answers: its copy is kept in `late`, to be
    /// delivered by the test, and `stalled` notified.
    stall: std::sync::atomic::AtomicBool,
    stalled: tokio::sync::Notify,
    late: std::sync::Mutex<Option<clax_http::site_host::SiteCopy>>,
    /// When set, the next send is held open until the test sends on its
    /// other end (or drops it), `stalled` notified, and then taken in.
    pause: std::sync::Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
    /// How many erases from now fail, undone.
    erase_failing: std::sync::atomic::AtomicUsize,
    /// The artifacts whose erases fail, undone, until removed.
    erase_refused: std::sync::Mutex<std::collections::BTreeSet<String>>,
    /// Whether the instance's app data moves (`AppDataOp::FoldMark`) never
    /// answer ([`StallFold`]).
    fold_stall: std::sync::atomic::AtomicBool,
}

/// The instance's app data host in these tests: its own, but for an app
/// data move that never answers while [`ObjectSites::fold_stall`] is set.
struct StallFold {
    inner: Arc<dyn clax_http::app_data_host::AppDataHost>,
    sites: Arc<ObjectSites>,
}

#[async_trait::async_trait]
impl clax_http::app_data_host::AppDataHost for StallFold {
    async fn call(
        &self,
        aid: &clax_core::ArtifactId,
        op: clax_store::app_data::AppDataOp,
    ) -> clax_core::Result<clax_store::app_data::AppDataReply> {
        if matches!(op, clax_store::app_data::AppDataOp::FoldMark)
            && self
                .sites
                .fold_stall
                .load(std::sync::atomic::Ordering::SeqCst)
        {
            std::future::pending::<()>().await;
        }
        self.inner.call(aid, op).await
    }

    async fn erase(&self, aid: &clax_core::ArtifactId) -> clax_core::Result<()> {
        self.inner.erase(aid).await
    }

    async fn catch_up_audit(&self, aid: &clax_core::ArtifactId) -> clax_core::Result<()> {
        self.inner.catch_up_audit(aid).await
    }
}

#[async_trait::async_trait]
impl clax_http::site_host::SiteHost for ObjectSites {
    fn served_here(&self) -> bool {
        false
    }

    async fn send(
        &self,
        aid: &clax_core::ArtifactId,
        copy: clax_http::site_host::SiteCopy,
    ) -> clax_core::Result<Option<u64>> {
        use std::sync::atomic::Ordering;
        if self
            .failing
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
            .is_ok()
        {
            return Err(clax_core::CoreError::TaskFailed);
        }
        if self.stall.load(Ordering::SeqCst) {
            *self.late.lock().unwrap() = Some(copy.clone());
            self.stalled.notify_one();
            std::future::pending::<()>().await;
        }
        let pause = self.pause.lock().unwrap().take();
        if let Some(open) = pause {
            *self.late.lock().unwrap() = Some(copy.clone());
            self.stalled.notify_one();
            let _ = open.await;
        }
        let moved = self
            .instance
            .get()
            .unwrap()
            .app_data_state(aid)
            .is_ok_and(|s| s.moved);
        let owner = self.owner_token.get().unwrap();
        let wire = serde_json::to_string(&copy).unwrap();
        assert!(
            !wire.contains(owner.as_str()),
            "a copy carries the owner's token"
        );
        let clax = self.clax.get().unwrap();
        assert_eq!(
            Some(&copy.keys),
            clax.site_keys.as_ref(),
            "the copy carries the keys the instance's visitor secrets and IDs are made with"
        );
        self.sent.lock().unwrap().push((copy.clone(), moved));
        let refused = clax_http::site_host::take_in(self.clax.get().unwrap(), copy).await?;
        let during = self.during.lock().unwrap().take();
        if let Some(f) = during {
            f();
        }
        if self.call_back.load(Ordering::SeqCst) {
            use clax_http::clax_link::InstanceLink as _;
            let handing = self.handing.get().unwrap();
            handing.session_reads("no-such-session", aid.as_str()).await;
        }
        Ok(refused)
    }

    async fn erase(&self, aid: &clax_core::ArtifactId) -> clax_core::Result<()> {
        use std::sync::atomic::Ordering;
        if self
            .erase_failing
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
            .is_ok()
            || self.erase_refused.lock().unwrap().contains(aid.as_str())
        {
            return Err(clax_core::CoreError::TaskFailed);
        }
        self.erased.lock().unwrap().push(aid.as_str().to_string());
        Ok(())
    }
}

/// What a clax's own server hands the instance in these tests, as the
/// Worker hands it (`clax_http::clax_link`): each handed site request is
/// rebuilt as the instance's object receives it (method,
/// path, headers and body, the clax's extensions left behind) and served
/// by the instance's router, then the instance's sync runs before the
/// answer goes back, as `Host::answer_clax` does: the handed artifact's
/// copy first, waiting for another send of it, then the rest, never
/// waiting (which the Worker runs after the answer).
struct Handing {
    instance: clax_http::state::AppState,
    router: axum::Router,
    /// The instance's one sync, which [`served_elsewhere`] also hands
    /// the test, as the Worker's instance has one.
    sync: Arc<clax_http::site_host::SiteSync>,
    /// The site requests handed over.
    handed: std::sync::Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl clax_http::clax_link::InstanceLink for Handing {
    async fn hand(
        &self,
        aid: &clax_core::ArtifactId,
        caller: &clax_http::site_access::SiteCaller,
        req: axum::http::Request<axum::body::Body>,
    ) -> axum::http::Response<axum::body::Body> {
        let (parts, body) = req.into_parts();
        let method = parts.method.clone();
        self.handed
            .lock()
            .unwrap()
            .push(format!("{} {}", parts.method, parts.uri.path()));
        let bytes = axum::body::to_bytes(body, 64 << 20).await.unwrap();
        let mut b = axum::http::Request::builder()
            .method(parts.method)
            .uri(parts.uri);
        for (k, v) in &parts.headers {
            b = b.header(k, v);
        }
        let req = b
            .extension(axum::extract::ConnectInfo(clax_http::auth::Conn {
                peer: std::net::SocketAddr::from(([127, 0, 0, 1], 50_000)),
                local: std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
            }))
            .body(axum::body::Body::from(bytes))
            .unwrap();
        let res = clax_server::routes::site::serve_handed(
            &self.router,
            &self.instance,
            aid,
            caller.clone(),
            req,
        )
        .await;
        if !matches!(method, axum::http::Method::GET | axum::http::Method::HEAD) {
            self.sync.flush_one(&self.instance, aid.as_str()).await;
        }
        self.sync.flush_for_clax(&self.instance).await;
        res
    }

    async fn session_reads(&self, session: &str, aid: &str) -> bool {
        let reads = clax_http::clax_link::session_reads(&self.instance.store, session, aid)
            .unwrap_or(false);
        // The instance flushes after every call from a clax, before it
        // answers, never waiting for another send (`Host::answer_clax`).
        self.sync.flush_for_clax(&self.instance).await;
        reads
    }
}

/// A hosted daemon whose sites are served elsewhere ([`ObjectSites`]): the
/// site, the sites, the router of the clax's own server, and the sync the
/// Worker runs after each request. The clax's server keeps no audit copy
/// of its documents' changes, holds no draft of its own, and hands the
/// instance what it cannot answer ([`Handing`]).
async fn served_elsewhere() -> (
    Site,
    Arc<ObjectSites>,
    axum::Router,
    Arc<clax_http::site_host::SiteSync>,
) {
    served_elsewhere_timed(None).await
}

/// [`served_elsewhere`], its sends' waits timed by `timer` when given
/// (`clax_http::site_host::Sends::on`).
async fn served_elsewhere_timed(
    timer: Option<Arc<clax_testkit::ManualSleeper>>,
) -> (
    Site,
    Arc<ObjectSites>,
    axum::Router,
    Arc<clax_http::site_host::SiteSync>,
) {
    let sites = Arc::new(ObjectSites::default());
    let clock = Arc::new(ManualClock::at("2026-10-22T10:00:00Z"));
    let host = sites.clone();
    let ts = TestServer::spawn_hosted_with(clock.clone(), Some(SECRET), move |s| {
        s.app_data = Arc::new(StallFold {
            inner: s.app_data.clone(),
            sites: host.clone(),
        });
        s.site_host = host;
        if let Some(t) = timer {
            s.site_sends = Arc::new(clax_http::site_host::Sends::on(t));
        }
    })
    .await;
    let origin = format!("http://localhost:{}", ts.addr.port());
    let raw = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let site = Site {
        ts,
        clock,
        origin,
        raw,
    };
    let a = site.ts.store.clone();
    assert!(sites.instance.set(a.clone()).is_ok());
    let dir = tempfile::tempdir().unwrap();
    let b = Arc::new(
        clax_store::Store::open_with_clock(
            &clax_core::Home::at(dir.path().join("ax")),
            site.clock.clone(),
        )
        .unwrap()
        .with_content(a.content().clone()),
    );
    let mut clax = site.ts.state.clone();
    clax.store = b.clone();
    // The clax's server holds a secret of its own and the visitor keys,
    // never the owner's token.
    clax.token = "the clax's own secret, which never leaves it".to_string();
    clax.site_keys = Some(clax_http::site_access::VisitorKeys::of_token(
        &site.ts.state.token,
    ));
    assert!(sites.owner_token.set(site.ts.state.token.clone()).is_ok());
    clax.events = clax_core::EventBus::new();
    clax.live_ids = Arc::new(clax_realtime::live::LiveIds::default());
    clax.site_host = Arc::new(clax_http::site_host::LocalSites);
    clax.wrap_cache = Arc::new(clax_http::wrap_cache::WrapCache::new(
        clax_http::wrap_cache::DEFAULT_MAX_BYTES,
    ));
    clax.app_data = Arc::new(clax_http::app_data_host::MovingAppData::without_audit(
        clax_http::app_data_host::NoImport(clax_http::app_data_host::LocalAppData::new(
            a.home().clone(),
            a.clock(),
        )),
        b.clone(),
    ));
    clax.drafts = Arc::new(clax_core::drafts::Drafts::new(site.clock.clone()));
    let sync = Arc::new(clax_http::site_host::SiteSync::new(&site.ts.state));
    let handing = Arc::new(Handing {
        instance: site.ts.state.clone(),
        router: clax_server::router::build_router(site.ts.state.clone()),
        sync: sync.clone(),
        handed: std::sync::Mutex::default(),
    });
    clax.instance_link = Some(handing.clone());
    assert!(sites.handing.set(handing).is_ok());
    let router = clax_server::router::build_router(clax.clone());
    assert!(sites.clax.set(clax).is_ok());
    assert!(sites.dir.set(dir).is_ok());
    (site, sites, router, sync)
}

/// Redeems `src` on `aid`'s site host through `router` beside [`STATE`]'s
/// cookie: the site session's `Cookie` header, or `None` when it does not
/// redeem there.
async fn redeem_on(site: &Site, router: &axum::Router, aid: &str, src: &str) -> Option<String> {
    use tower::ServiceExt as _;
    let path = &src[src.find("/_clax/session").expect("a session address")..];
    let req = axum::http::Request::get(path)
        .header("host", site.site_host(aid))
        .header("cookie", format!("clax_site_state={STATE}"))
        .body(axum::body::Body::empty())
        .unwrap();
    let res = router.clone().oneshot(req).await.unwrap();
    res.headers()
        .get_all("set-cookie")
        .iter()
        .map(|c| c.to_str().unwrap())
        .find(|c| c.starts_with("clax_site="))
        .map(|c| c.split(';').next().unwrap().to_string())
}

/// A site code minted for a site served elsewhere: the artifact's app data
/// moves first, one copy carries its rows, the holder's and the code's,
/// the code redeems there and not at the instance, and the admission is
/// kept; removing the share and then signing out each refuse the next site
/// request there once the instance's sync ran.
#[tokio::test]
async fn a_code_for_a_site_served_elsewhere_redeems_there_alone() {
    let (site, sites, clax, sync) = served_elsewhere().await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let (sam, sam_pid) = site.member(&owner, "Sam").await;
    let share = site.share(&owner, &aid, &sam_pid).await;
    let (s, src) = site.code(&sam, &aid, json!({"partitioned": true})).await;
    assert_eq!(s, 200);
    {
        let sent = sites.sent.lock().unwrap();
        assert_eq!(sent.len(), 1, "one call");
        let (copy, moved) = &sent[0];
        assert!(moved, "the artifact's app data moved before the copy left");
        assert_eq!(copy.artifact, aid);
        assert_eq!(
            copy.keys,
            clax_http::site_access::VisitorKeys::of_token(&site.ts.state.token)
        );
        assert_eq!(copy.rows.len(), 2, "the artifact's rows and the holder's");
        assert_eq!(copy.code.as_ref().unwrap().artifact_id, aid);
    }
    let a = site.ts.store.clone();
    assert!(
        a.app_data_state(&clax_core::ArtifactId::parse(&aid).unwrap())
            .unwrap()
            .moved
    );
    let admitted = a.clax_admissions(None).unwrap();
    assert_eq!(admitted.len(), 1);
    assert_eq!(
        admitted[0].holder,
        clax_store::site_sessions::Holder::Person(sam_pid.clone())
    );
    // The instance keeps no redeemable copy: presented there, it signs no
    // one in (and is not spent for the clax's server).
    assert!(!sets_session(&site.redeem(&aid, &src).await));
    let cookie = redeem_on(&site, &clax, &aid, &src)
        .await
        .expect("it redeems there");
    for p in ["/", "/a.css", "/_clax/v/1/"] {
        assert_eq!(
            answer_of(&site, &clax, &aid, p, &cookie).await.0,
            200,
            "{p}"
        );
    }
    // Removing the share: the next request there is refused.
    let (s, _) = site
        .send(
            &owner,
            reqwest::Method::DELETE,
            &format!("/api/hosted/artifacts/{aid}/shares/{share}"),
            Value::Null,
        )
        .await;
    assert!(s == 200 || s == 204, "{s}");
    sync.flush(&site.ts.state).await;
    assert_eq!(answer_of(&site, &clax, &aid, "/", &cookie).await.0, 401);
    // Shared again and signed in again, then signed out.
    site.share(&owner, &aid, &sam_pid).await;
    sync.flush(&site.ts.state).await;
    let (_, src) = site.code(&sam, &aid, json!({"partitioned": true})).await;
    let cookie = redeem_on(&site, &clax, &aid, &src).await.unwrap();
    assert_eq!(answer_of(&site, &clax, &aid, "/", &cookie).await.0, 200);
    let (s, _) = site
        .send(
            &sam,
            reqwest::Method::POST,
            "/api/hosted/signout",
            json!({}),
        )
        .await;
    assert!(s == 200 || s == 204, "{s}");
    sync.flush(&site.ts.state).await;
    assert_eq!(answer_of(&site, &clax, &aid, "/", &cookie).await.0, 401);
    assert!(!sync.behind());
}

/// At the top level (`/site-signin`), a link viewer's code goes to the
/// site's own server too; turning the link off refuses the next request
/// there, a new version is served there, and deleting the artifact erases
/// its own server's storage and forgets its admissions.
#[tokio::test]
async fn a_link_viewers_site_served_elsewhere_follows_the_instance() {
    let (site, sites, clax, sync) = served_elsewhere().await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let link = format!("/api/hosted/artifacts/{aid}/link");
    let (s, v) = site
        .send(
            &owner,
            reqwest::Method::PUT,
            &link,
            json!({"access": "viewer"}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    sync.flush(&site.ts.state).await;
    assert!(
        sites
            .sent
            .lock()
            .unwrap()
            .iter()
            .any(|(c, _)| c.artifact == aid && c.code.is_none()),
        "its copy was sent before anyone was admitted"
    );
    let host = site.site_host(&aid);
    let r = site
        .public(
            &Browser::default(),
            reqwest::Method::GET,
            &format!("/site-signin?host={host}&next=%2F&state={STATE}"),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 302);
    let to = r.headers()[LOCATION].to_str().unwrap().to_string();
    let cookie = redeem_on(&site, &clax, &aid, &to)
        .await
        .expect("it redeems there");
    assert_eq!(answer_of(&site, &clax, &aid, "/", &cookie).await.0, 200);
    let r = site
        .ts
        .authed(
            site.ts
                .client
                .post(format!("{}/api/artifacts/{aid}/versions", site.ts.base)),
        )
        .json(&json!({"if_version": 1, "files": {
            "index.html": {"content": "<h1>Plan, again</h1>", "encoding": "utf8"},
        }}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 201);
    sync.flush(&site.ts.state).await;
    let (_, _, body) = answer_of(&site, &clax, &aid, "/", &cookie).await;
    assert!(String::from_utf8_lossy(&body).contains("Plan, again"));
    site.send(&owner, reqwest::Method::PUT, &link, json!({"access": null}))
        .await;
    sync.flush(&site.ts.state).await;
    assert_eq!(answer_of(&site, &clax, &aid, "/", &cookie).await.0, 401);
    let r = site
        .ts
        .authed(
            site.ts
                .client
                .delete(format!("{}/api/artifacts/{aid}", site.ts.base)),
        )
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success(), "{}", r.status());
    sync.flush(&site.ts.state).await;
    assert_eq!(*sites.erased.lock().unwrap(), [aid]);
    assert!(site.ts.store.clax_admissions(None).unwrap().is_empty());
}

/// A link viewer's site session on `aid`'s own server through `clax`
/// (`/site-signin` at the instance, redeemed there): its `Cookie` header.
async fn link_viewer_on(site: &Site, clax: &axum::Router, aid: &str) -> String {
    let host = site.site_host(aid);
    let r = site
        .public(
            &Browser::default(),
            reqwest::Method::GET,
            &format!("/site-signin?host={host}&next=%2F&state={STATE}"),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 302);
    let to = r.headers()[LOCATION].to_str().unwrap().to_string();
    redeem_on(site, clax, aid, &to)
        .await
        .expect("it redeems there")
}

/// How many copies of `aid` were sent.
fn copies_of(sites: &ObjectSites, aid: &str) -> usize {
    sites
        .sent
        .lock()
        .unwrap()
        .iter()
        .filter(|(c, _)| c.artifact == aid)
        .count()
}

/// A clax's object that calls the instance back while it takes a copy in
/// (as one re-checking a room socket opened with a hosted session does,
/// `POST /_internal/clax/session-reads`, whose answer the instance gives
/// after a flush of its own), with a second change to the same artifact
/// landing meanwhile: the flush that holds the artifact's send ends, the
/// call back's flush never waits on that send, and the second change
/// reaches the object before the first flush returns.
#[tokio::test]
async fn a_copy_whose_object_calls_back_never_waits_on_its_own_send() {
    use std::sync::atomic::Ordering;
    let (site, sites, clax, sync) = served_elsewhere().await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let link = format!("/api/hosted/artifacts/{aid}/link");
    let (s, v) = site
        .send(
            &owner,
            reqwest::Method::PUT,
            &link,
            json!({"access": "viewer"}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    sync.flush(&site.ts.state).await;
    let cookie = link_viewer_on(&site, &clax, &aid).await;
    assert_eq!(answer_of(&site, &clax, &aid, "/", &cookie).await.0, 200);
    let before = copies_of(&sites, &aid);
    // While the version's copy is taken in, another request turns the
    // link off.
    let (store, events, off) = (
        site.ts.store.clone(),
        site.ts.state.events.clone(),
        aid.clone(),
    );
    *sites.during.lock().unwrap() = Some(Box::new(move || {
        store
            .set_link_access(&clax_core::audit::AuditCtx::DAEMON, &off, None)
            .unwrap();
        events.publish(clax_core::Event::SiteAccess {
            artifact_id: off,
            world: false,
        });
    }));
    sites.call_back.store(true, Ordering::SeqCst);
    let r = site
        .ts
        .authed(
            site.ts
                .client
                .post(format!("{}/api/artifacts/{aid}/versions", site.ts.base)),
        )
        .json(&json!({"if_version": 1, "files": {
            "index.html": {"content": "<h1>Plan, again</h1>", "encoding": "utf8"},
        }}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 201);
    clax_testkit::within(
        "the flush whose copy's object calls the instance back",
        sync.flush(&site.ts.state),
    )
    .await;
    assert!(
        copies_of(&sites, &aid) >= before + 2,
        "the version's copy, then the link's"
    );
    assert_eq!(
        answer_of(&site, &clax, &aid, "/", &cookie).await.0,
        401,
        "the link turned off reached the object before the flush returned"
    );
    assert!(!sync.behind(), "nothing is left due");
}

/// A flush dropped while its copy is in flight (its request cancelled)
/// owes back what it took: the artifact stays due, and the next flush
/// sends it.
#[tokio::test]
async fn a_flush_dropped_mid_send_leaves_its_artifact_due() {
    use std::sync::atomic::Ordering;
    let (site, sites, _clax, sync) = served_elsewhere().await;
    let _owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let state = &site.ts.state;
    sites.stall.store(true, Ordering::SeqCst);
    tokio::select! {
        _ = sync.flush(state) => panic!("a send that never answers ended its flush"),
        _ = sites.stalled.notified() => {}
    }
    assert_eq!(copies_of(&sites, &aid), 0);
    assert!(sync.behind(), "the copy is owed back");
    sites.stall.store(false, Ordering::SeqCst);
    sync.flush(state).await;
    assert_eq!(copies_of(&sites, &aid), 1, "sent by the next flush");
    assert!(!sync.behind());
}

/// A send that never answers fails after [`SEND_TIMEOUT`], and a wait for
/// another send of the same artifact after [`HOLD_TIMEOUT`]: the flush
/// ends, the artifact stays due, and it is sent once the way is clear.
///
/// [`SEND_TIMEOUT`]: clax_http::site_host::SEND_TIMEOUT
/// [`HOLD_TIMEOUT`]: clax_http::site_host::HOLD_TIMEOUT
#[tokio::test]
async fn a_send_or_a_wait_that_never_ends_fails_in_time_and_stays_due() {
    use clax_http::site_host::{HOLD_TIMEOUT, SEND_TIMEOUT};
    use std::sync::atomic::Ordering;
    let timer = Arc::new(clax_testkit::ManualSleeper::default());
    let (site, sites, _clax, sync) = served_elsewhere_timed(Some(timer.clone())).await;
    let _owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let state = &site.ts.state;
    // Its first copy (and its app data's move), before any send stalls.
    sync.flush(state).await;
    let before = copies_of(&sites, &aid);
    state.events.publish(clax_core::Event::SiteRows {
        artifact_id: aid.clone(),
    });
    sites.stall.store(true, Ordering::SeqCst);
    let (_, fired) = tokio::join!(
        clax_testkit::within("the flush", sync.flush(state)),
        async {
            timer.wait_for(SEND_TIMEOUT, 1).await;
            timer.fire(SEND_TIMEOUT)
        }
    );
    assert_eq!(fired, 1);
    assert!(sync.behind(), "the copy that timed out stays due");
    sites.stall.store(false, Ordering::SeqCst);
    // Another send holds it all the while.
    let held = state.site_sends.hold(&aid).await.unwrap();
    let (_, fired) = tokio::join!(
        clax_testkit::within("the flush", sync.flush(state)),
        async {
            timer.wait_for(HOLD_TIMEOUT, 1).await;
            timer.fire(HOLD_TIMEOUT)
        }
    );
    assert_eq!(fired, 1);
    assert_eq!(copies_of(&sites, &aid), before);
    assert!(sync.behind(), "still due");
    drop(held);
    sync.flush(state).await;
    assert_eq!(copies_of(&sites, &aid), before + 1);
    assert!(!sync.behind());
}

/// An artifact's first copy whose send never answers fails after
/// [`SEND_TIMEOUT`], its app data having moved first (that move's own
/// bound let go once it answered): the copy stays due, and is sent once
/// its server answers.
///
/// [`SEND_TIMEOUT`]: clax_http::site_host::SEND_TIMEOUT
#[tokio::test]
async fn a_first_copy_whose_send_never_answers_fails_in_time_and_stays_due() {
    use clax_http::site_host::SEND_TIMEOUT;
    use std::sync::atomic::Ordering;
    let timer = Arc::new(clax_testkit::ManualSleeper::default());
    let (site, sites, _clax, sync) = served_elsewhere_timed(Some(timer.clone())).await;
    let _owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let state = &site.ts.state;
    let id = clax_core::ArtifactId::parse(&aid).unwrap();
    sites.stall.store(true, Ordering::SeqCst);
    let (_, fired) = tokio::join!(
        clax_testkit::within("the flush", sync.flush(state)),
        async {
            // The send stalls once the move has answered: the one bound
            // waiting is the send's.
            sites.stalled.notified().await;
            timer.wait_for(SEND_TIMEOUT, 1).await;
            timer.fire(SEND_TIMEOUT)
        }
    );
    assert_eq!(fired, 1);
    assert_eq!(copies_of(&sites, &aid), 0);
    assert!(
        state.store.app_data_state(&id).unwrap().moved,
        "the move answered before the send"
    );
    assert!(sync.behind(), "the first copy stays due");
    sites.stall.store(false, Ordering::SeqCst);
    sync.flush(state).await;
    assert_eq!(copies_of(&sites, &aid), 1);
    assert!(!sync.behind());
}

/// A copy whose send timed out arrives at the artifact's server after a
/// newer one was taken: it is answered as taken and changes nothing, so
/// the link turned off in between stays off and nothing is left due. The
/// same copy without a sequence would have been taken in.
#[tokio::test]
async fn a_copy_that_timed_out_and_arrives_late_never_overwrites_a_newer_one() {
    use clax_http::site_host::SEND_TIMEOUT;
    use std::sync::atomic::Ordering;
    let timer = Arc::new(clax_testkit::ManualSleeper::default());
    let (site, sites, clax, sync) = served_elsewhere_timed(Some(timer.clone())).await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let state = &site.ts.state;
    let link = format!("/api/hosted/artifacts/{aid}/link");
    let (s, _) = site
        .send(
            &owner,
            reqwest::Method::PUT,
            &link,
            json!({"access": "viewer"}),
        )
        .await;
    assert_eq!(s, 200);
    sync.flush(state).await;
    let cookie = link_viewer_on(&site, &clax, &aid).await;
    assert_eq!(answer_of(&site, &clax, &aid, "/", &cookie).await.0, 200);
    // A copy with the link on leaves, and its send times out.
    sites.stall.store(true, Ordering::SeqCst);
    state.events.publish(clax_core::Event::SiteRows {
        artifact_id: aid.clone(),
    });
    let (_, fired) = tokio::join!(
        clax_testkit::within("the flush", sync.flush(state)),
        async {
            timer.wait_for(SEND_TIMEOUT, 1).await;
            timer.fire(SEND_TIMEOUT)
        }
    );
    assert_eq!(fired, 1);
    let late = sites
        .late
        .lock()
        .unwrap()
        .take()
        .expect("the copy in flight");
    sites.stall.store(false, Ordering::SeqCst);
    // The link goes off, and that copy is taken.
    let (s, _) = site
        .send(&owner, reqwest::Method::PUT, &link, json!({"access": null}))
        .await;
    assert_eq!(s, 200);
    sync.flush(state).await;
    assert_eq!(answer_of(&site, &clax, &aid, "/", &cookie).await.0, 401);
    assert!(!sync.behind());
    // The first copy arrives now.
    let clax_state = sites.clax.get().unwrap();
    let refused = clax_http::site_host::take_in(clax_state, late.clone())
        .await
        .unwrap();
    assert!(refused.is_some(), "refused as older than the last taken");
    assert_eq!(
        answer_of(&site, &clax, &aid, "/", &cookie).await.0,
        401,
        "the late copy changed nothing"
    );
    assert!(!sync.behind(), "and nothing is due");
    let mut unsequenced = late;
    unsequenced.seq = 0;
    clax_http::site_host::take_in(clax_state, unsequenced)
        .await
        .unwrap();
    assert_eq!(
        answer_of(&site, &clax, &aid, "/", &cookie).await.0,
        200,
        "without its sequence the late copy would have let the viewer back in"
    );
}

/// A copy of a holder's rows alone whose send timed out, arriving after the
/// holder signed out and a newer copy was taken, does not sign them back
/// in: the timeout left the artifact's whole copy due, which overtakes it.
#[tokio::test]
async fn a_late_copy_of_a_holders_rows_never_brings_back_a_session() {
    use clax_http::site_host::SEND_TIMEOUT;
    use std::sync::atomic::Ordering;
    let timer = Arc::new(clax_testkit::ManualSleeper::default());
    let (site, sites, clax, sync) = served_elsewhere_timed(Some(timer.clone())).await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let state = &site.ts.state;
    let (sam, sam_pid) = site.member(&owner, "Sam").await;
    site.share(&owner, &aid, &sam_pid).await;
    sync.flush(state).await;
    let (s, src) = site.code(&sam, &aid, json!({"partitioned": true})).await;
    assert_eq!(s, 200);
    let cookie = redeem_on(&site, &clax, &aid, &src).await.unwrap();
    assert_eq!(answer_of(&site, &clax, &aid, "/", &cookie).await.0, 200);
    // Sam's rows alone leave (their reading changed), and time out.
    sites.stall.store(true, Ordering::SeqCst);
    state.events.publish(clax_core::Event::Access {
        artifact_id: None,
        of: vec![clax_core::events::AccessOf::Person(sam_pid.clone())],
    });
    let (_, fired) = tokio::join!(
        clax_testkit::within("the flush", sync.flush(state)),
        async {
            timer.wait_for(SEND_TIMEOUT, 1).await;
            timer.fire(SEND_TIMEOUT)
        }
    );
    assert_eq!(fired, 1);
    let late = sites
        .late
        .lock()
        .unwrap()
        .take()
        .expect("the copy in flight");
    assert!(!clax_http::site_host::carries_artifact(&late), "rows alone");
    sites.stall.store(false, Ordering::SeqCst);
    let (s, _) = site
        .send(
            &sam,
            reqwest::Method::POST,
            "/api/hosted/signout",
            json!({}),
        )
        .await;
    assert!(s == 200 || s == 204, "{s}");
    sync.flush(state).await;
    assert_eq!(answer_of(&site, &clax, &aid, "/", &cookie).await.0, 401);
    assert!(!sync.behind());
    let refused = clax_http::site_host::take_in(sites.clax.get().unwrap(), late)
        .await
        .unwrap();
    assert!(refused.is_some(), "refused as older than the last taken");
    assert_eq!(
        answer_of(&site, &clax, &aid, "/", &cookie).await.0,
        401,
        "the late rows brought nothing back"
    );
    assert!(!sync.behind());
}

/// The instance starting again numbers its copies after every copy it sent
/// before: its sends start anew in memory, their sequence does not.
#[tokio::test]
async fn an_instance_started_again_numbers_its_copies_after_the_last() {
    let (site, sites, _clax, sync) = served_elsewhere().await;
    let _owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let state = &site.ts.state;
    sync.flush(state).await;
    let last = |sites: &ObjectSites| sites.sent.lock().unwrap().last().unwrap().0.seq;
    let before = last(&sites);
    assert!(before > 0, "a copy carries its sequence");
    let mut again = state.clone();
    again.site_sends = Arc::new(clax_http::site_host::Sends::default());
    let fresh = clax_http::site_host::SiteSync::new(&again);
    again.events.publish(clax_core::Event::SiteRows {
        artifact_id: aid.clone(),
    });
    fresh.flush(&again).await;
    let after = last(&sites);
    assert!(after > before, "{after} after {before}");
    assert_eq!(
        sites.clax.get().unwrap().store.clax_copy_taken().unwrap(),
        after,
        "the server took it in"
    );
}

/// A page's asset upload handed to the instance while another send of its
/// artifact is in flight: the upload's answer waits for that send, then
/// for its own copy, so the page's next request lists the asset.
#[tokio::test]
async fn a_handed_upload_answers_once_its_artifacts_server_holds_the_asset() {
    use clax_http::site_host::HOLD_TIMEOUT;
    let timer = Arc::new(clax_testkit::ManualSleeper::default());
    let (site, _sites, clax, sync) = served_elsewhere_timed(Some(timer.clone())).await;
    let owner = site.owner().await;
    let (aid, cookie) = owners_db_site(&site, &owner, &clax, "Album").await;
    let state = &site.ts.state;
    sync.flush(state).await;
    let held = state.site_sends.hold(&aid).await.unwrap();
    let boundary = "XboundaryX";
    let form = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"n.txt\"\r\nContent-Type: text/plain\r\n\r\nnotes\r\n--{boundary}--\r\n"
    );
    let ty = format!("multipart/form-data; boundary={boundary}");
    let upload = on_clax(
        &site,
        &clax,
        &aid,
        "POST",
        "/_clax/api/assets",
        &cookie,
        Some((&ty, form.into_bytes())),
    );
    let ((s, b), ()) = tokio::join!(upload, async {
        // The upload's answer waits for the send in flight.
        timer.wait_for(HOLD_TIMEOUT, 1).await;
        drop(held);
    });
    assert_eq!(s, 201, "{}", String::from_utf8_lossy(&b));
    let asset = serde_json::from_slice::<Value>(&b).unwrap()["asset"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (s, b) = on_clax(
        &site,
        &clax,
        &aid,
        "GET",
        "/_clax/api/assets",
        &cookie,
        None,
    )
    .await;
    assert_eq!(s, 200);
    let listed = serde_json::from_slice::<Value>(&b).unwrap();
    assert_eq!(listed["assets"][0]["id"], asset.as_str(), "{listed}");
}

/// A page's upload handed to the instance waits for its own artifact's
/// send; a link turned off on another artifact meanwhile is sent by its own
/// request's flush, not held back behind that wait. That flush then waits
/// for the upload's artifact too (another flush holds it taken), and
/// returns once its send lets go: the upload's change to X was made while
/// the link-off's flush ran, so it falls among what it catches up on.
#[tokio::test]
async fn a_revocation_made_while_a_handed_write_waits_is_sent_by_its_own_request() {
    use clax_http::site_host::HOLD_TIMEOUT;
    let timer = Arc::new(clax_testkit::ManualSleeper::default());
    let (site, _sites, clax, sync) = served_elsewhere_timed(Some(timer.clone())).await;
    let owner = site.owner().await;
    let state = &site.ts.state;
    let (x, cookie) = owners_db_site(&site, &owner, &clax, "Album").await;
    let y = site.artifact("Plan").await;
    let link = format!("/api/hosted/artifacts/{y}/link");
    let (s, _) = site
        .send(
            &owner,
            reqwest::Method::PUT,
            &link,
            json!({"access": "viewer"}),
        )
        .await;
    assert_eq!(s, 200);
    sync.flush(state).await;
    let viewer = link_viewer_on(&site, &clax, &y).await;
    assert_eq!(answer_of(&site, &clax, &y, "/", &viewer).await.0, 200);
    let held = state.site_sends.hold(&x).await.unwrap();
    // Y's link goes off: heard, its request's own flush not yet run.
    let mark = sync.mark(state);
    let (s, _) = site
        .send(&owner, reqwest::Method::PUT, &link, json!({"access": null}))
        .await;
    assert_eq!(s, 200);
    let boundary = "XboundaryX";
    let form = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"n.txt\"\r\nContent-Type: text/plain\r\n\r\nnotes\r\n--{boundary}--\r\n"
    );
    let ty = format!("multipart/form-data; boundary={boundary}");
    let upload = on_clax(
        &site,
        &clax,
        &x,
        "POST",
        "/_clax/api/assets",
        &cookie,
        Some((&ty, form.into_bytes())),
    );
    let ((s, _), refused) = tokio::join!(upload, async {
        timer.wait_for(HOLD_TIMEOUT, 1).await;
        // The link-off request's own flush, while the upload waits: Y's
        // copy goes first, then it waits for X beside the upload.
        let (refused, ()) = tokio::join!(
            async {
                timer.wait_for(HOLD_TIMEOUT, 2).await;
                let refused = answer_of(&site, &clax, &y, "/", &viewer).await.0;
                drop(held);
                refused
            },
            async {
                clax_testkit::within("the revocation's flush", sync.flush_since(state, mark)).await;
            }
        );
        refused
    });
    assert_eq!(s, 201);
    assert_eq!(
        refused, 401,
        "the link turned off reached its object before its request answered"
    );
}

/// A flush whose send is in flight, then times out, counts as behind
/// throughout: the host keeps its alarm wanted while it runs and after.
#[tokio::test]
async fn a_flush_whose_send_times_out_keeps_the_alarm_wanted_throughout() {
    use clax_http::site_host::SEND_TIMEOUT;
    use std::sync::atomic::Ordering;
    let timer = Arc::new(clax_testkit::ManualSleeper::default());
    let (site, sites, _clax, sync) = served_elsewhere_timed(Some(timer.clone())).await;
    let _owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let state = &site.ts.state;
    sync.flush(state).await;
    assert!(!sync.behind());
    sites.stall.store(true, Ordering::SeqCst);
    state.events.publish(clax_core::Event::SiteRows {
        artifact_id: aid.clone(),
    });
    let (_, during) = tokio::join!(
        clax_testkit::within("the flush after a clax's call", sync.flush_for_clax(state)),
        async {
            timer.wait_for(SEND_TIMEOUT, 1).await;
            let during = sync.behind();
            timer.fire(SEND_TIMEOUT);
            during
        }
    );
    assert!(during, "behind while its send is in flight");
    assert!(sync.behind(), "and after it timed out");
}

/// A handed write's own artifact is sent to its server before the write
/// is answered even when another flush took that artifact off the due
/// list first and has not sent it yet.
#[tokio::test]
async fn a_handed_writes_artifact_is_sent_though_another_flush_took_it_first() {
    use clax_http::site_host::HOLD_TIMEOUT;
    let timer = Arc::new(clax_testkit::ManualSleeper::default());
    let (site, sites, _clax, sync) = served_elsewhere_timed(Some(timer.clone())).await;
    let _owner = site.owner().await;
    let x = site.artifact("Album").await;
    let state = &site.ts.state;
    sync.flush(state).await;
    let before = copies_of(&sites, &x);
    let held = state.site_sends.hold(&x).await.unwrap();
    // The write's change, heard and taken by another flush, which then
    // waits for X.
    state.events.publish(clax_core::Event::SiteRows {
        artifact_id: x.clone(),
    });
    let (_, sent_by_then, ()) = tokio::join!(
        clax_testkit::within("the other flush", sync.flush(state)),
        async {
            clax_testkit::within("the write's own send", sync.flush_one(state, &x)).await;
            copies_of(&sites, &x)
        },
        async {
            timer.wait_for(HOLD_TIMEOUT, 2).await;
            drop(held);
        }
    );
    assert!(
        sent_by_then > before,
        "a copy of X was sent before the write's answer"
    );
}

/// An instance whose copy sequence fell behind what a clax's server took
/// (its store restored or replaced while the servers kept theirs) learns
/// it from the first copy refused: the artifact stays due, and the next
/// copy is numbered past it and taken.
#[tokio::test]
async fn an_instance_whose_sequence_fell_behind_a_server_recovers_at_the_first_refusal() {
    let (site, sites, _clax, sync) = served_elsewhere().await;
    let _owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let state = &site.ts.state;
    sync.flush(state).await;
    let clax_store = sites.clax.get().unwrap().store.clone();
    let ahead = u64::MAX / 2;
    clax_store.clax_copy_take(ahead).unwrap();
    state.events.publish(clax_core::Event::SiteRows {
        artifact_id: aid.clone(),
    });
    sync.flush(state).await;
    assert_eq!(clax_store.clax_copy_taken().unwrap(), ahead, "refused");
    assert!(sync.behind(), "the refused copy stays due");
    sync.flush(state).await;
    let taken = clax_store.clax_copy_taken().unwrap();
    assert!(taken > ahead, "the next copy is taken: {taken}");
    assert!(!sync.behind());
}

/// A number no copy could carry (its epoch would not fit the number's high
/// half), reported by one clax's server, moves nothing: the sequence the
/// other claxen's copies are numbered by stays where it was.
#[tokio::test]
async fn a_number_no_copy_could_carry_moves_the_sequence_nowhere() {
    let (site, _sites, _clax, _sync) = served_elsewhere().await;
    let state = &site.ts.state;
    let sends = state.site_sends.clone();
    let before = state.store.call(move |st| sends.mint(st)).await.unwrap();
    for wrong in [u64::MAX, u64::MAX - 5, (u32::MAX as u64) << 32] {
        let sends = state.site_sends.clone();
        let refused = state.store.call(move |st| sends.overtake(st, wrong)).await;
        assert!(refused.is_err(), "{wrong:#x} is refused");
    }
    let sends = state.site_sends.clone();
    let after = state.store.call(move |st| sends.mint(st)).await.unwrap();
    assert_eq!(after >> 32, before >> 32, "the epoch is where it was");
    assert_eq!(after, before + 1, "and the count goes on");
}

/// A link turned off while another send holds its artifact: the flush
/// after a call from a clax's object does not wait and leaves it due; a
/// request's own flush waits for that send to let go and then sends it.
/// Answered 2xx, the change is sent or due, never neither.
#[tokio::test]
async fn a_revocation_while_its_artifact_is_held_is_sent_or_due_never_neither() {
    let (site, sites, clax, sync) = served_elsewhere().await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let link = format!("/api/hosted/artifacts/{aid}/link");
    let state = &site.ts.state;
    let (s, _) = site
        .send(
            &owner,
            reqwest::Method::PUT,
            &link,
            json!({"access": "viewer"}),
        )
        .await;
    assert_eq!(s, 200);
    sync.flush(state).await;
    let cookie = link_viewer_on(&site, &clax, &aid).await;
    let before = copies_of(&sites, &aid);
    let held = state.site_sends.hold(&aid).await.unwrap();
    let (s, _) = site
        .send(&owner, reqwest::Method::PUT, &link, json!({"access": null}))
        .await;
    assert_eq!(s, 200);
    clax_testkit::within(
        "a flush after a clax's call, its artifact held",
        sync.flush_for_clax(state),
    )
    .await;
    assert_eq!(copies_of(&sites, &aid), before, "not sent while held");
    assert!(sync.behind(), "but due");
    let (_, ()) = tokio::join!(
        clax_testkit::within("the flush", sync.flush(state)),
        async {
            tokio::task::yield_now().await;
            drop(held);
        }
    );
    assert_eq!(copies_of(&sites, &aid), before + 1);
    assert_eq!(answer_of(&site, &clax, &aid, "/", &cookie).await.0, 401);
    assert!(!sync.behind());
}

/// An artifact shared by link, sent to its own server, with a link
/// viewer signed in there: the owner, the artifact, its link's address
/// and the viewer's `Cookie` header.
async fn shared_by_link(
    site: &Site,
    clax: &axum::Router,
    sync: &clax_http::site_host::SiteSync,
) -> (Browser, String, String, String) {
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let link = format!("/api/hosted/artifacts/{aid}/link");
    let (s, _) = site
        .send(
            &owner,
            reqwest::Method::PUT,
            &link,
            json!({"access": "viewer"}),
        )
        .await;
    assert_eq!(s, 200);
    sync.flush(&site.ts.state).await;
    let cookie = link_viewer_on(site, clax, &aid).await;
    assert_eq!(answer_of(site, clax, &aid, "/", &cookie).await.0, 200);
    (owner, aid, link, cookie)
}

/// The link at `link` turned off by `owner`, answered 200.
async fn link_off(site: &Site, owner: &Browser, link: &str) {
    let (s, _) = site
        .send(owner, reqwest::Method::PUT, link, json!({"access": null}))
        .await;
    assert_eq!(s, 200);
}

/// A link turned off while another flush's copy of its artifact, read with
/// the link on, is in flight, and a third flush took the change off the
/// due list and waits for that send: the link-off's own flush returns only
/// once the artifact's server refuses the link's viewer. A flush after a
/// call from a clax's object meanwhile waits for none of it.
#[tokio::test]
async fn a_change_another_flush_took_reaches_its_server_before_its_own_flush_returns() {
    use clax_http::site_host::HOLD_TIMEOUT;
    let timer = Arc::new(clax_testkit::ManualSleeper::default());
    let (site, sites, clax, sync) = served_elsewhere_timed(Some(timer.clone())).await;
    let (owner, aid, link, cookie) = shared_by_link(&site, &clax, &sync).await;
    let state = &site.ts.state;
    // A: a copy read with the link on, held open at its server.
    let (go, paused) = tokio::sync::oneshot::channel::<()>();
    *sites.pause.lock().unwrap() = Some(paused);
    state.events.publish(clax_core::Event::SiteRows {
        artifact_id: aid.clone(),
    });
    let mut go = Some(go);
    let ((), refused) = tokio::join!(
        async {
            clax_testkit::within("A's flush", sync.flush(state)).await;
        },
        async {
            sites.stalled.notified().await;
            let mark = sync.mark(state);
            link_off(&site, &owner, &link).await;
            // C takes the link-off and waits for A's send.
            let ((), refused) = tokio::join!(
                async {
                    clax_testkit::within("C's flush", sync.flush(state)).await;
                },
                async {
                    timer.wait_for(HOLD_TIMEOUT, 1).await;
                    // B: the link-off's own flush, which finds nothing due.
                    let b = sync.flush_since(state, mark);
                    tokio::pin!(b);
                    tokio::select! {
                        () = &mut b => {}
                        () = timer.wait_for(HOLD_TIMEOUT, 2) => {
                            clax_testkit::within(
                                "a flush after a clax's call",
                                sync.flush_for_clax(state),
                            )
                            .await;
                            drop(go.take());
                            clax_testkit::within("B's flush", b).await;
                        }
                    }
                    let refused = answer_of(&site, &clax, &aid, "/", &cookie).await.0;
                    drop(go.take());
                    refused
                }
            );
            refused
        }
    );
    assert_eq!(
        refused, 401,
        "the link turned off reached its server before its own flush returned"
    );
    assert_eq!(answer_of(&site, &clax, &aid, "/", &cookie).await.0, 401);
    assert!(!sync.behind(), "nothing is left due");
}

/// A link turned off whose change another flush took and reads only after
/// the link-off's own flush began (another send held the artifact): that
/// flush waits for the other's copy, which carries the change, to land,
/// and sends nothing of its own.
#[tokio::test]
async fn a_change_another_flush_took_and_reads_later_is_waited_for_not_sent_twice() {
    use clax_http::site_host::HOLD_TIMEOUT;
    let timer = Arc::new(clax_testkit::ManualSleeper::default());
    let (site, sites, clax, sync) = served_elsewhere_timed(Some(timer.clone())).await;
    let (owner, aid, link, cookie) = shared_by_link(&site, &clax, &sync).await;
    let state = &site.ts.state;
    let before = copies_of(&sites, &aid);
    let mut held = Some(state.site_sends.hold(&aid).await.unwrap());
    let mark = sync.mark(state);
    link_off(&site, &owner, &link).await;
    let ((), refused) = tokio::join!(
        async {
            // A takes the link-off and waits for the send holding it.
            clax_testkit::within("A's flush", sync.flush(state)).await;
        },
        async {
            timer.wait_for(HOLD_TIMEOUT, 1).await;
            let b = sync.flush_since(state, mark);
            tokio::pin!(b);
            tokio::select! {
                () = &mut b => {}
                () = timer.wait_for(HOLD_TIMEOUT, 2) => {
                    drop(held.take());
                    clax_testkit::within("B's flush", b).await;
                }
            }
            let refused = answer_of(&site, &clax, &aid, "/", &cookie).await.0;
            drop(held.take());
            refused
        }
    );
    assert_eq!(
        refused, 401,
        "the link turned off reached its server before its own flush returned"
    );
    assert_eq!(copies_of(&sites, &aid), before + 1, "A's copy alone");
    assert!(!sync.behind());
}

/// A link turned off whose change another flush took, whose send then
/// times out: the link-off's own flush sends a copy of its own, read after
/// the change; when that times out too, the artifact is left due, never
/// neither, and the next flush refuses the viewer.
#[tokio::test]
async fn a_change_whose_other_send_times_out_is_sent_by_its_own_flush_or_left_due() {
    use clax_http::site_host::{HOLD_TIMEOUT, SEND_TIMEOUT};
    use std::sync::atomic::Ordering;
    let timer = Arc::new(clax_testkit::ManualSleeper::default());
    let (site, sites, clax, sync) = served_elsewhere_timed(Some(timer.clone())).await;
    let (owner, aid, link, cookie) = shared_by_link(&site, &clax, &sync).await;
    let state = &site.ts.state;
    let mark = sync.mark(state);
    link_off(&site, &owner, &link).await;
    sites.stall.store(true, Ordering::SeqCst);
    let ((), (others, own)) =
        tokio::join!(
            async {
                // A takes the link-off, and its send never answers.
                clax_testkit::within("A's flush", sync.flush(state)).await;
            },
            async {
                timer.wait_for(SEND_TIMEOUT, 1).await;
                let others = sites.late.lock().unwrap().take().expect("A's copy");
                let b = sync.flush_since(state, mark);
                tokio::pin!(b);
                tokio::select! {
                    () = &mut b => {}
                    () = async {
                        timer.wait_for(HOLD_TIMEOUT, 1).await;
                        assert_eq!(timer.fire(SEND_TIMEOUT), 1, "A's send times out");
                        timer.wait_for(SEND_TIMEOUT, 1).await;
                        assert_eq!(timer.fire(SEND_TIMEOUT), 1, "B's own send times out");
                    } => {
                        clax_testkit::within("B's flush", b).await;
                    }
                }
                let own =
                    sites.late.lock().unwrap().take().expect(
                        "the link-off's own flush sent a copy of its own before it returned",
                    );
                (others, own)
            }
        );
    assert!(own.seq > others.seq, "read after A's");
    assert!(sync.behind(), "neither copy was taken: the artifact is due");
    sites.stall.store(false, Ordering::SeqCst);
    sync.flush(state).await;
    assert_eq!(answer_of(&site, &clax, &aid, "/", &cookie).await.0, 401);
    assert!(!sync.behind());
}

/// A hosted daemon whose sites are served elsewhere, with artifacts X and
/// Y sent, and a flush (A) whose copy of X is held open at X's server
/// until `go` is dropped or sent on: `a` is that flush, on a task.
struct XInFlight {
    site: Site,
    sites: Arc<ObjectSites>,
    sync: Arc<clax_http::site_host::SiteSync>,
    timer: Arc<clax_testkit::ManualSleeper>,
    owner: Browser,
    x: String,
    y: String,
    go: Option<tokio::sync::oneshot::Sender<()>>,
    a: tokio::task::JoinHandle<()>,
}

async fn x_in_flight() -> XInFlight {
    let timer = Arc::new(clax_testkit::ManualSleeper::default());
    let (site, sites, _clax, sync) = served_elsewhere_timed(Some(timer.clone())).await;
    let owner = site.owner().await;
    let x = site.artifact("Plan").await;
    let y = site.artifact("Notes").await;
    let state = site.ts.state.clone();
    sync.flush(&state).await;
    let (go, paused) = tokio::sync::oneshot::channel::<()>();
    *sites.pause.lock().unwrap() = Some(paused);
    state.events.publish(clax_core::Event::SiteRows {
        artifact_id: x.clone(),
    });
    let a = tokio::spawn({
        let sync = sync.clone();
        async move { sync.flush(&state).await }
    });
    sites.stalled.notified().await;
    XInFlight {
        site,
        sites,
        sync,
        timer,
        owner,
        x,
        y,
        go: Some(go),
        a,
    }
}

impl XInFlight {
    /// Runs `flush` to its end, failing should it wait for a send's hold
    /// (X's, held by A's send all the while).
    async fn without_waiting(&self, what: &str, flush: impl std::future::Future<Output = ()>) {
        use clax_http::site_host::HOLD_TIMEOUT;
        tokio::select! {
            () = flush => {}
            () = self.timer.wait_for(HOLD_TIMEOUT, 1) => {
                panic!("{what} waited for X's send, which its request did not change")
            }
        }
    }

    /// Lets A's copy of X land, and A end: nothing is left due.
    async fn land(mut self) {
        drop(self.go.take());
        clax_testkit::within("A's flush", self.a).await.unwrap();
        assert!(!self.sync.behind(), "{:?}", self.sync.behind_by());
    }

    /// [`XInFlight::land`] after a copy of Y was taken in while A's copy
    /// of X was held open. These sites are one server over one store
    /// ([`ObjectSites`]), so one copy sequence for every artifact (the
    /// Worker keeps one per clax): A's copy of X, numbered before Y's,
    /// arrives after it and is refused as older, and A leaves X's whole
    /// copy due again, which the next flush sends.
    async fn land_refused(mut self) {
        drop(self.go.take());
        clax_testkit::within("A's flush", self.a).await.unwrap();
        let by = self.sync.behind_by();
        assert_eq!(by.len(), 2, "{by:?}");
        assert!(
            by[0].starts_with("due ") && by[1].starts_with("again "),
            "{by:?}"
        );
        assert!(
            by.iter().all(|b| b.contains(&format!("{:?}", self.x))),
            "X alone: {by:?}"
        );
        self.sync.flush(&self.site.ts.state).await;
        assert!(!self.sync.behind(), "{:?}", self.sync.behind_by());
    }
}

/// While another flush's send of X is held open, a read's flush and the
/// flush of a write to Y alone return without waiting for it: a request's
/// flush waits only for what changed while it was handled.
#[tokio::test]
async fn a_read_and_a_write_elsewhere_never_wait_on_another_artifacts_send() {
    let t = x_in_flight().await;
    let state = &t.site.ts.state;
    let mark = t.sync.mark(state);
    let (s, _) = t
        .site
        .send(
            &t.owner,
            reqwest::Method::GET,
            "/api/artifacts",
            Value::Null,
        )
        .await;
    assert_eq!(s, 200);
    t.without_waiting("a read's flush", t.sync.flush_since(state, mark))
        .await;
    let before = copies_of(&t.sites, &t.y);
    let mark = t.sync.mark(state);
    let (s, _) = t
        .site
        .send(
            &t.owner,
            reqwest::Method::PUT,
            &format!("/api/hosted/artifacts/{}/link", t.y),
            json!({"access": "viewer"}),
        )
        .await;
    assert_eq!(s, 200);
    t.without_waiting("a write to Y's flush", t.sync.flush_since(state, mark))
        .await;
    assert!(copies_of(&t.sites, &t.y) > before, "Y's change was sent");
    assert_eq!(copies_of(&t.sites, &t.x), 1, "X's held copy has not landed");
    t.land_refused().await;
}

/// A write to X refused while another flush's send of X is held open
/// changed nothing, so its flush waits on nothing.
#[tokio::test]
async fn a_refused_write_waits_on_no_send() {
    let t = x_in_flight().await;
    let state = &t.site.ts.state;
    let mark = t.sync.mark(state);
    let (s, _) = t
        .site
        .send(
            &Browser::default(),
            reqwest::Method::PUT,
            &format!("/api/hosted/artifacts/{}/link", t.x),
            json!({"access": "viewer"}),
        )
        .await;
    assert!(s == 401 || s == 403, "{s}");
    t.without_waiting("a refused write's flush", t.sync.flush_since(state, mark))
        .await;
    t.land().await;
}

/// A flush of no request of its own (the alarm's, a socket message's, a
/// push's) catches up on nothing another flush holds.
#[tokio::test]
async fn a_flush_of_no_request_waits_on_no_other_flushs_send() {
    let t = x_in_flight().await;
    let state = &t.site.ts.state;
    t.without_waiting("the alarm's flush", t.sync.flush(state))
        .await;
    t.land().await;
}

/// A flush (F) takes a link-off on X, its send of X times out, and F goes
/// on to a later round whose send is held open, X kept among what it has
/// still to give back. The link-off's own flush meanwhile finds X held by
/// F, sends it itself, and returns with the viewer refused: X is never
/// out of every flush's reach while F still runs.
#[tokio::test]
async fn a_change_whose_send_failed_in_a_flush_still_running_is_caught_up() {
    use clax_http::site_host::{HOLD_TIMEOUT, SEND_TIMEOUT};
    use std::sync::atomic::Ordering;
    let timer = Arc::new(clax_testkit::ManualSleeper::default());
    let (site, sites, clax, sync) = served_elsewhere_timed(Some(timer.clone())).await;
    let (owner, x, link, cookie) = shared_by_link(&site, &clax, &sync).await;
    let state = &site.ts.state;
    let w = site.artifact("Gone").await;
    let z = site.artifact("Later").await;
    sync.flush(state).await;
    // B's change, and W deleted so that F's first round sends something.
    let mark = sync.mark(state);
    link_off(&site, &owner, &link).await;
    let r = site
        .ts
        .authed(
            site.ts
                .client
                .delete(format!("{}/api/artifacts/{w}", site.ts.base)),
        )
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success(), "{}", r.status());
    sites.stall.store(true, Ordering::SeqCst);
    let (go, paused) = tokio::sync::oneshot::channel::<()>();
    let mut go = Some(go);
    let ((), refused) = tokio::join!(
        async {
            clax_testkit::within("F's flush", sync.flush(state)).await;
        },
        async {
            // F's send of X never answers; Z's will be held open.
            sites.stalled.notified().await;
            let stalled = sites.late.lock().unwrap().take().expect("a copy in flight");
            assert_eq!(stalled.artifact, x, "F's send of X never answers");
            sites.stall.store(false, Ordering::SeqCst);
            *sites.pause.lock().unwrap() = Some(paused);
            state.events.publish(clax_core::Event::SiteRows {
                artifact_id: z.clone(),
            });
            timer.wait_for(SEND_TIMEOUT, 1).await;
            assert_eq!(timer.fire(SEND_TIMEOUT), 1, "F's send of X times out");
            sites.stalled.notified().await;
            let held = sites.late.lock().unwrap().take().expect("a copy held open");
            assert_eq!(held.artifact, z, "F's later round holds Z's send open");
            // F holds Z's send open, X among what it has still to give back.
            // Z changed while B's request was handled too, so B waits for
            // Z's send, let go once B waits.
            let ((), ()) = tokio::join!(
                async {
                    clax_testkit::within("B's flush", sync.flush_since(state, mark)).await;
                },
                async {
                    timer.wait_for(HOLD_TIMEOUT, 1).await;
                    drop(go.take());
                }
            );
            answer_of(&site, &clax, &x, "/", &cookie).await.0
        }
    );
    assert_eq!(
        refused, 401,
        "the link turned off reached X's server before its own flush returned"
    );
    sync.flush(state).await;
    assert!(!sync.behind(), "{:?}", sync.behind_by());
}

/// A deleted artifact whose erase failed is owed it in the store: an
/// instance that starts again (a sync with nothing in memory) finds it due
/// and its pass erases it, once, then owes nothing.
#[tokio::test]
async fn a_deleted_artifacts_owed_erase_outlives_the_instance() {
    use std::sync::atomic::Ordering;
    let (site, sites, _clax, sync) = served_elsewhere().await;
    let _owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let state = &site.ts.state;
    sync.flush(state).await;
    assert_eq!(copies_of(&sites, &aid), 1, "its server took a copy");
    sites.erase_failing.store(1, Ordering::SeqCst);
    let r = site
        .ts
        .authed(
            site.ts
                .client
                .delete(format!("{}/api/artifacts/{aid}", site.ts.base)),
        )
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success(), "{}", r.status());
    sync.flush(state).await;
    assert!(sites.erased.lock().unwrap().is_empty(), "the erase failed");
    // The instance starts again: what it had in memory is gone.
    drop(sync);
    let fresh = clax_http::site_host::SiteSync::new(state);
    assert!(
        fresh.passing(state).await,
        "the owed erase brings the alarm"
    );
    while fresh.pass(state, 10).await {}
    assert_eq!(
        *sites.erased.lock().unwrap(),
        std::slice::from_ref(&aid),
        "the pass erased it"
    );
    assert!(!fresh.passing(state).await, "nothing is owed after");
    while fresh.pass(state, 10).await {}
    assert_eq!(sites.erased.lock().unwrap().len(), 1, "once");
}

/// A hidden draft whose own store took a copy, deleted for good
/// (`Store::delete_draft`), which no event tells of: its ID.
fn purged_draft(st: &clax_store::Store) -> clax_core::ArtifactId {
    let ctx = clax_core::audit::AuditCtx::DAEMON;
    let p = clax_core::publish::validate(
        serde_json::from_value(json!({
            "title": "Draft",
            "contract": "clax@1.0",
            "files": {"index.html": {"content": "<h1>Draft</h1>", "encoding": "utf8"}}
        }))
        .unwrap(),
    )
    .unwrap();
    let d = st.create_draft(&ctx, None, p).unwrap();
    let did = clax_core::ArtifactId::parse(&d.artifact.id).unwrap();
    st.clax_object_made(&did).unwrap();
    assert!(st.delete_draft(&ctx, &did).unwrap());
    did
}

/// A hidden draft whose own store took a copy owes its erase when its row
/// is deleted for good, though no event says so: the pass erases its
/// store by its ID alone and forgets it, keys included.
#[tokio::test]
async fn a_draft_deleted_for_good_has_its_store_erased_by_the_pass() {
    let (site, sites, _clax, sync) = served_elsewhere().await;
    let _owner = site.owner().await;
    let state = &site.ts.state;
    let st = &site.ts.store;
    let did = purged_draft(st);
    sync.flush(state).await;
    assert!(
        sites.erased.lock().unwrap().is_empty(),
        "no event made it due"
    );
    assert!(sync.passing(state).await, "the owed erase brings the alarm");
    while sync.pass(state, 10).await {}
    assert_eq!(*sites.erased.lock().unwrap(), [did.as_str()]);
    assert!(st.clax_erases_owed(10).unwrap().is_empty());
    assert!(!st.clax_sessions_handed(&did).unwrap());
}

/// An erase owed after a pass found none, by a deletion no event tells of,
/// is erased by a later alarm's pass in the same run: whether one is owed
/// is read from the store each time, never remembered.
#[tokio::test]
async fn an_erase_owed_with_no_event_after_a_pass_is_erased_without_a_restart() {
    let (site, sites, _clax, sync) = served_elsewhere().await;
    let _owner = site.owner().await;
    let state = &site.ts.state;
    let st = &site.ts.store;
    sync.flush(state).await;
    while sync.pass(state, 10).await {}
    assert!(!sync.passing(state).await, "nothing is owed");
    let did = purged_draft(st);
    sync.flush(state).await;
    assert!(sync.passing(state).await, "the owed erase brings the alarm");
    while sync.pass(state, 10).await {}
    assert_eq!(*sites.erased.lock().unwrap(), [did.as_str()]);
    assert!(!sync.passing(state).await);
}

/// One deleted artifact whose own store never answers its erase holds up
/// no other: the pass goes on to the next one owed, and tries the failing
/// one again only after a wait that doubles with each failure in a row
/// (30 s, then 60 s), the alarm not wanted before it; once its store
/// answers, it is erased.
#[tokio::test]
async fn a_failing_erase_holds_up_no_other_and_is_tried_again_after_a_growing_wait() {
    let (site, sites, _clax, sync) = served_elsewhere().await;
    let _owner = site.owner().await;
    let state = &site.ts.state;
    let st = &site.ts.store;
    sync.flush(state).await;
    while sync.pass(state, 10).await {}
    // Owed at once, the failing one first (in ID order).
    let (x, y) = (purged_draft(st), purged_draft(st));
    let (a, b) = if x.as_str() < y.as_str() {
        (x, y)
    } else {
        (y, x)
    };
    sites
        .erase_refused
        .lock()
        .unwrap()
        .insert(a.as_str().to_string());
    assert!(sync.passing(state).await);
    sync.pass(state, 10).await;
    assert_eq!(
        *sites.erased.lock().unwrap(),
        [b.as_str()],
        "b in the same pass"
    );
    for wait in [30, 60] {
        assert!(!sync.passing(state).await, "no alarm before a's next try");
        site.clock.advance(wait - 1);
        assert!(!sync.passing(state).await, "nor a second before it");
        site.clock.advance(1);
        assert!(sync.passing(state).await, "a's next try is due");
        sync.pass(state, 10).await;
        assert_eq!(sites.erased.lock().unwrap().len(), 1, "a failed again");
    }
    sites.erase_refused.lock().unwrap().clear();
    site.clock.advance(120);
    assert!(sync.passing(state).await);
    while sync.pass(state, 10).await {}
    assert_eq!(*sites.erased.lock().unwrap(), [b.as_str(), a.as_str()]);
    assert!(!sync.passing(state).await, "nothing is owed after");
}

/// A pass of no artifact (a limit of 0, as the Worker's test routes hold
/// the pass with `CLAX_TEST_PASS_BATCH`) erases nothing and says nothing
/// more is due of it, the erase still owed.
#[tokio::test]
async fn a_pass_of_none_erases_nothing_and_says_so() {
    let (site, sites, _clax, sync) = served_elsewhere().await;
    let _owner = site.owner().await;
    let state = &site.ts.state;
    sync.flush(state).await;
    while sync.pass(state, 10).await {}
    purged_draft(&site.ts.store);
    assert!(!sync.pass(state, 0).await, "nothing more of a pass of none");
    assert!(sites.erased.lock().unwrap().is_empty());
    assert!(sync.passing(state).await, "the erase is still owed");
}

/// An artifact's app data move before its first copy that never answers
/// fails after [`SEND_TIMEOUT`]: the copy goes all the same, the artifact
/// stays due for the move, and the next flush moves it.
///
/// [`SEND_TIMEOUT`]: clax_http::site_host::SEND_TIMEOUT
#[tokio::test]
async fn an_app_data_move_that_never_answers_fails_in_time() {
    use clax_http::site_host::SEND_TIMEOUT;
    use std::sync::atomic::Ordering;
    let timer = Arc::new(clax_testkit::ManualSleeper::default());
    let (site, sites, _clax, sync) = served_elsewhere_timed(Some(timer.clone())).await;
    let _owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let state = &site.ts.state;
    let id = clax_core::ArtifactId::parse(&aid).unwrap();
    assert!(!state.store.app_data_state(&id).unwrap().moved, "not yet");
    sites.fold_stall.store(true, Ordering::SeqCst);
    let (_, fired) = tokio::join!(
        clax_testkit::within("the flush", sync.flush(state)),
        async {
            timer.wait_for(SEND_TIMEOUT, 1).await;
            timer.fire(SEND_TIMEOUT)
        }
    );
    assert_eq!(fired, 1);
    assert_eq!(copies_of(&sites, &aid), 1, "the copy went all the same");
    assert!(sync.behind(), "the move stays due");
    sites.fold_stall.store(false, Ordering::SeqCst);
    sync.flush(state).await;
    assert!(state.store.app_data_state(&id).unwrap().moved);
    assert!(!sync.behind());
}

/// A deleted artifact is gone for sending: once its deletion erased its own
/// server, a pull from that server, a change marked due and a pass over
/// every artifact each send it no copy and leave nothing due, the pull
/// answering that the instance holds no such artifact. Each erases its
/// server again (an erase is idempotent) rather than send.
#[tokio::test]
async fn a_deleted_artifact_is_sent_no_copy_and_left_due_nowhere() {
    use clax_http::site_host::{Pulled, SiteSync, pull};
    let (site, sites, _clax, sync) = served_elsewhere().await;
    let _owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let state = &site.ts.state;
    sync.flush(state).await;
    let copies = || {
        sites
            .sent
            .lock()
            .unwrap()
            .iter()
            .filter(|(c, _)| c.artifact == aid)
            .count()
    };
    assert_eq!(copies(), 1, "its copy at its creation");
    let r = site
        .ts
        .authed(
            site.ts
                .client
                .delete(format!("{}/api/artifacts/{aid}", site.ts.base)),
        )
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success(), "{}", r.status());
    sync.flush(state).await;
    assert_eq!(*sites.erased.lock().unwrap(), std::slice::from_ref(&aid));
    let id = clax_core::ArtifactId::parse(&aid).unwrap();
    // (a) Its server asks for its copy.
    assert_eq!(
        pull(state, &id).await.unwrap(),
        Pulled {
            found: false,
            complete: false
        }
    );
    assert_eq!(copies(), 1, "a pull sends no copy");
    // (b) A change to its site's rows marked due.
    state.events.publish(clax_core::Event::SiteRows {
        artifact_id: aid.clone(),
    });
    sync.flush(state).await;
    assert_eq!(copies(), 1, "a marked flush sends no copy");
    assert!(!sync.behind(), "nothing is left due");
    // (c) A pass over every artifact.
    state.store.clax_sync_restart().unwrap();
    let pass = SiteSync::new(state);
    while pass.pass(state, 10).await {}
    assert_eq!(copies(), 1, "a pass sends no copy");
    assert!(!pass.behind());
    assert!(
        sites.erased.lock().unwrap().iter().all(|e| *e == aid),
        "only it was erased"
    );
    assert!(site.ts.store.clax_admissions(None).unwrap().is_empty());
}

/// `b`'s request through the app host of a daemon whose sites are served
/// elsewhere, as the Worker's instance serves it (`Host::serve`,
/// crates/clax-worker/src/instance.rs): the router answers it, then the
/// sync sends what its events made due before the answer leaves. Its
/// status.
async fn as_the_worker(
    site: &Site,
    sync: &clax_http::site_host::SiteSync,
    b: &Browser,
    method: reqwest::Method,
    path: &str,
    body: Value,
) -> u16 {
    let (s, _) = site.send(b, method, path, body).await;
    sync.flush(&site.ts.state).await;
    s
}

/// A write under an artifact's API paths that is refused (a caller signed
/// in or not, who may not make it) makes the instance send its own server
/// nothing and leaves nothing due, on every path that changes rows its site
/// reads; an accepted one sends its copy.
#[tokio::test]
async fn a_refused_write_sends_an_artifacts_server_nothing() {
    use reqwest::Method;
    let (site, sites, _clax, sync) = served_elsewhere().await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let (sam, sam_pid) = site.member(&owner, "Sam").await;
    sync.flush(&site.ts.state).await;
    let copies = || {
        sites
            .sent
            .lock()
            .unwrap()
            .iter()
            .filter(|(c, _)| c.artifact == aid)
            .count()
    };
    let before = copies();
    let asset = "01J0000000000000000000000A";
    let writes = [
        (
            Method::PATCH,
            format!("/api/artifacts/{aid}"),
            json!({"title": "Mine"}),
        ),
        (Method::DELETE, format!("/api/artifacts/{aid}"), Value::Null),
        (
            Method::POST,
            format!("/api/artifacts/{aid}/assets"),
            Value::Null,
        ),
        (
            Method::DELETE,
            format!("/api/artifacts/{aid}/assets/{asset}"),
            Value::Null,
        ),
        (
            Method::POST,
            format!("/api/artifacts/{aid}/installs"),
            json!({"install": "x"}),
        ),
        (
            Method::PUT,
            format!("/api/artifacts/{aid}/capability-approval"),
            json!({}),
        ),
        (
            Method::DELETE,
            format!("/api/artifacts/{aid}/capability-approval/net"),
            Value::Null,
        ),
        (
            Method::POST,
            format!("/api/artifacts/{aid}/permissions"),
            Value::Null,
        ),
        (
            Method::PUT,
            format!("/api/artifacts/{aid}/tags"),
            json!({"tags": ["mine"]}),
        ),
        (
            Method::POST,
            format!("/api/artifacts/{aid}/head"),
            Value::Null,
        ),
        (
            Method::POST,
            format!("/api/artifacts/{aid}/versions"),
            json!({"if_version": 1, "files": {"index.html": {"content": "<h1>Mine</h1>", "encoding": "utf8"}}}),
        ),
        (
            Method::POST,
            format!("/api/artifacts/{aid}/versions:restore"),
            json!({"version": 1}),
        ),
        (
            Method::PUT,
            format!("/api/hosted/artifacts/{aid}/link"),
            json!({"access": "viewer"}),
        ),
        (
            Method::PUT,
            format!("/api/hosted/artifacts/{aid}/shares"),
            json!({"person": sam_pid, "access": "editor"}),
        ),
        (
            Method::DELETE,
            format!("/api/hosted/artifacts/{aid}/shares/x"),
            Value::Null,
        ),
        (
            Method::PUT,
            format!("/api/hosted/artifacts/{aid}/comments"),
            json!({"comments": false}),
        ),
    ];
    for b in [&Browser::default(), &sam] {
        for (method, path, body) in &writes {
            let s = as_the_worker(&site, &sync, b, method.clone(), path, body.clone()).await;
            assert!(s >= 400, "{method} {path} was refused: {s}");
            assert_eq!(copies(), before, "{method} {path} ({s}) sends no copy");
            assert!(!sync.behind(), "{method} {path} leaves nothing due");
        }
    }
    // Accepted: sharing it sends its copy.
    let s = as_the_worker(
        &site,
        &sync,
        &owner,
        Method::PUT,
        &format!("/api/hosted/artifacts/{aid}/shares"),
        json!({"person": sam_pid, "access": "viewer"}),
    )
    .await;
    assert_eq!(s, 200);
    assert_eq!(copies(), before + 1, "a share sends the artifact its copy");
    assert!(!sync.behind());
}

/// Every artifact is sent its copy at its creation, admitted or not: a
/// site opened to the world answers a visitor no one admitted.
#[tokio::test]
async fn a_world_site_served_elsewhere_answers_a_visitor_never_admitted() {
    let (site, sites, clax, sync) = served_elsewhere().await;
    let _owner = site.owner().await;
    let aid = site.artifact("Open plan").await;
    sync.flush(&site.ts.state).await;
    {
        let sent = sites.sent.lock().unwrap();
        let ours: Vec<_> = sent.iter().filter(|(c, _)| c.artifact == aid).collect();
        assert_eq!(ours.len(), 1, "one copy at its creation");
        assert_eq!(ours[0].0.rows.len(), 1, "the artifact's rows alone");
        assert!(ours[0].0.code.is_none());
    }
    let r = site
        .ts
        .authed(
            site.ts
                .client
                .patch(format!("{}/api/artifacts/{aid}", site.ts.base)),
        )
        .json(&json!({"site_access": "world"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200, "{}", r.text().await.unwrap());
    sync.flush(&site.ts.state).await;
    let (status, _, body) = answer_of(&site, &clax, &aid, "/", "").await;
    assert_eq!(status, 200);
    assert!(String::from_utf8_lossy(&body).contains("Open plan"));
    assert!(
        site.ts.store.clax_admissions(None).unwrap().is_empty(),
        "nobody was admitted"
    );
    assert!(!sync.behind());
}

/// A clax's server that holds no copy asks for it once
/// (`clax_http::site_host::pull`): an artifact the instance holds is sent
/// its copy by the ordinary path before the answer, which says it was
/// found, and the server then answers as the original; an ID no artifact
/// has is sent nothing. Each answer says whether a pass has sent every
/// artifact its copy.
#[tokio::test]
async fn a_clax_with_no_copy_pulls_it_and_hears_whether_every_artifact_has_one() {
    use clax_http::site_host::{Pulled, pull};
    let (site, sites, clax, _sync) = served_elsewhere().await;
    let _owner = site.owner().await;
    let aid = site.artifact("Made before").await;
    let r = site
        .ts
        .authed(
            site.ts
                .client
                .patch(format!("{}/api/artifacts/{aid}", site.ts.base)),
        )
        .json(&json!({"site_access": "world"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let sent_to = |a: &str| {
        sites
            .sent
            .lock()
            .unwrap()
            .iter()
            .filter(|(c, _)| c.artifact == a)
            .count()
    };
    assert_eq!(sent_to(&aid), 0, "no sync ran: the server holds no copy");
    let state = &site.ts.state;
    let id = clax_core::ArtifactId::parse(&aid).unwrap();
    assert_eq!(
        pull(state, &id).await.unwrap(),
        Pulled {
            found: true,
            complete: false
        }
    );
    assert_eq!(sent_to(&aid), 1, "one copy, sent before the answer");
    let (status, _, body) = answer_of(&site, &clax, &aid, "/", "").await;
    assert_eq!(status, 200);
    assert!(String::from_utf8_lossy(&body).contains("Made before"));
    let none = clax_core::ArtifactId::parse("zzzzzzzzzzzz").unwrap();
    assert_eq!(
        pull(state, &none).await.unwrap(),
        Pulled {
            found: false,
            complete: false
        }
    );
    assert_eq!(sent_to("zzzzzzzzzzzz"), 0);
    let pass = clax_http::site_host::SiteSync::new(state);
    while pass.pass(state, 10).await {}
    assert_eq!(
        pull(state, &none).await.unwrap(),
        Pulled {
            found: false,
            complete: true
        },
        "every artifact has its copy"
    );
}

/// A pull whose send failed leaves the artifact due: the instance's next
/// flush sends its copy, though no event made it due.
#[tokio::test]
async fn a_pull_whose_send_failed_is_sent_again() {
    use std::sync::atomic::Ordering;
    let (site, sites, _clax, sync) = served_elsewhere().await;
    let _owner = site.owner().await;
    let aid = site.artifact("Pulled late").await;
    let id = clax_core::ArtifactId::parse(&aid).unwrap();
    let state = &site.ts.state;
    sync.flush(state).await;
    let clax = sites.clax.get().unwrap();
    assert!(clax.store.clax_holds(&id).unwrap(), "the creation's copy");
    // A server that lost its copy asks again, and that send fails.
    sites.failing.store(1, Ordering::SeqCst);
    let sent = sites.sent.lock().unwrap().len();
    assert!(clax_http::site_host::pull(state, &id).await.is_err());
    assert_eq!(sites.sent.lock().unwrap().len(), sent, "nothing sent");
    assert!(sync.behind(), "left due");
    sync.flush(state).await;
    assert_eq!(sites.sent.lock().unwrap().len(), sent + 1, "sent again");
    assert!(!sync.behind());
}

/// A server that holds no copy of its artifact never takes a copy of
/// holders' rows alone (an app host room's admission sends one) as its
/// first: it is refused and imports nothing, and the whole copy is taken.
#[tokio::test]
async fn a_first_copy_of_holders_rows_alone_is_refused() {
    let (site, sites, _clax, _sync) = served_elsewhere().await;
    let _owner = site.owner().await;
    let aid = site.artifact("Held by none").await;
    let id = clax_core::ArtifactId::parse(&aid).unwrap();
    let state = &site.ts.state;
    let clax = sites.clax.get().unwrap();
    assert!(!clax.store.clax_holds(&id).unwrap());
    let holders = state
        .store
        .export_holder(&clax_store::site_sessions::Holder::Owner, None)
        .unwrap();
    let copy = clax_http::site_host::SiteCopy {
        artifact: aid.clone(),
        keys: state.visitor_keys(),
        rows: vec![holders],
        code: None,
        sessions: None,
        seq: 0,
    };
    assert!(!clax_http::site_host::carries_artifact(&copy));
    let refused = clax_http::site_host::take_in(clax, copy).await;
    assert!(
        matches!(refused, Err(clax_core::CoreError::Invalid { .. })),
        "{refused:?}"
    );
    assert!(!clax.store.clax_holds(&id).unwrap(), "nothing imported");
    let whole = clax_http::site_host::SiteCopy {
        artifact: aid.clone(),
        keys: state.visitor_keys(),
        rows: vec![state.store.export_clax(&id).unwrap()],
        code: None,
        sessions: None,
        seq: 0,
    };
    assert!(clax_http::site_host::carries_artifact(&whole));
    clax_http::site_host::take_in(clax, whole).await.unwrap();
    assert!(clax.store.clax_holds(&id).unwrap());
}

/// A site session the instance's own store made before the artifact's own
/// server took any copy (as every session made before each site was served
/// by its artifact's own server) goes with the first copy, and that server
/// then answers its cookie as the instance did: a read, a document write
/// and a room socket's opening. It is sent once: a later copy carries none,
/// so none comes back there. Its browser session ending at the instance
/// refuses it there at the next sync, as for a session made after.
#[tokio::test]
async fn a_site_session_made_before_the_first_copy_goes_with_it() {
    let (site, sites, clax, sync) = served_elsewhere().await;
    let owner = site.owner().await;
    let r = site
        .ts
        .authed(
            site.ts
                .client
                .post(format!("{}/api/artifacts", site.ts.base)),
        )
        .json(&json!({"contract": "clax@1.0", "title": "Board",
            "capabilities": {"db": {}, "room": {}},
            "files": {"index.html": {"content": "<h1>Board</h1>", "encoding": "utf8"}}}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 201);
    let aid = r.json::<Value>().await.unwrap()["artifact"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let id = clax_core::ArtifactId::parse(&aid).unwrap();
    // Made at the instance, as the instance made every site session before.
    let st = site.ts.store.clone();
    let browser = clax_core::secret::sha256_hex(owner.cookie.as_deref().unwrap());
    let code = st
        .site_code_mint(
            &id,
            &clax_store::site_sessions::Holder::Owner,
            Some(&browser),
            true,
            STATE,
        )
        .unwrap();
    let (session, _, _) = st
        .site_code_redeem(&code, &id, Some(STATE))
        .unwrap()
        .expect("it redeems at the instance");
    let cookie = format!("clax_site={session}");
    assert_eq!(
        answer_of(&site, &clax, &aid, "/", &cookie).await.0,
        401,
        "its server holds no copy yet"
    );
    clax_http::site_host::pull(&site.ts.state, &id)
        .await
        .unwrap();
    {
        let sent = sites.sent.lock().unwrap();
        let first = sent.iter().rfind(|(c, _)| c.artifact == aid).unwrap();
        assert!(first.0.sessions.is_some(), "the first copy carries them");
    }
    assert!(st.clax_sessions_handed(&id).unwrap());
    assert_eq!(answer_of(&site, &clax, &aid, "/", &cookie).await.0, 200);
    let (s, b) = on_clax(
        &site,
        &clax,
        &aid,
        "PUT",
        "/_clax/api/docs/notes/n1",
        &cookie,
        Some(("application/json", br#"{"data": {"t": 1}}"#.to_vec())),
    )
    .await;
    assert_eq!(s, 200, "{}", String::from_utf8_lossy(&b));
    // The room's access check lets it in (no upgrade here: what follows
    // is the socket's own refusal of a plain GET), and refuses no cookie.
    let room = "/_clax/api/room?peer=0123456789abcdef";
    let (s, b) = on_clax(&site, &clax, &aid, "GET", room, &cookie, None).await;
    assert!(
        ![401, 403, 404].contains(&s),
        "{s} {}",
        String::from_utf8_lossy(&b)
    );
    assert_eq!(
        on_clax(&site, &clax, &aid, "GET", room, "", None).await.0,
        401
    );
    // A later copy carries none.
    clax_http::site_host::pull(&site.ts.state, &id)
        .await
        .unwrap();
    {
        let sent = sites.sent.lock().unwrap();
        let last = sent.iter().rfind(|(c, _)| c.artifact == aid).unwrap();
        assert!(last.0.sessions.is_none(), "sent once");
    }
    // The browser session behind it ends at the instance.
    let (s, _) = site
        .send(
            &owner,
            reqwest::Method::POST,
            "/api/hosted/signout",
            json!({}),
        )
        .await;
    assert!(s == 200 || s == 204, "{s}");
    sync.flush(&site.ts.state).await;
    assert_eq!(answer_of(&site, &clax, &aid, "/", &cookie).await.0, 401);
    assert!(!sync.behind());
}

/// The artifacts made before the sync heard of them are sent by a pass,
/// a bounded batch at a time in ID order, resumed by a sync made after a
/// restart where the last one stopped, and its end is recorded.
#[tokio::test]
async fn a_pass_sends_the_artifacts_made_before_the_sync_in_batches() {
    let (site, sites, _clax, _first) = served_elsewhere().await;
    let _owner = site.owner().await;
    for t in ["One", "Two", "Three"] {
        site.artifact(t).await;
    }
    let state = &site.ts.state;
    let all = state.store.clax_sync_batch("", 100).unwrap();
    assert!(all.len() >= 3, "{all:?}");
    let sent = || -> Vec<String> {
        sites
            .sent
            .lock()
            .unwrap()
            .iter()
            .map(|(c, _)| c.artifact.clone())
            .collect()
    };
    let sync = clax_http::site_host::SiteSync::new(state);
    sync.flush(state).await;
    assert!(sent().is_empty(), "the sync heard of none of them");
    assert!(sync.passing(state).await, "the first pass is due");
    assert!(sync.pass(state, 2).await, "more is left");
    assert_eq!(sent(), all[..2]);
    // After a restart: where the pass stopped.
    let again = clax_http::site_host::SiteSync::new(state);
    while again.pass(state, 2).await {}
    assert_eq!(sent(), all, "each once, in ID order");
    assert!(!again.passing(state).await);
    assert!(state.store.clax_sync_state().unwrap().complete_at.is_some());
}

/// A browser signing out is sent only to the claxen it was admitted to,
/// and only its holder's rows: Ann's three artifacts get her rows, Bob's
/// gets nothing, and her next request on each is refused while his is
/// served.
#[tokio::test]
async fn a_sign_out_is_sent_only_where_its_browser_was_admitted() {
    let (site, sites, clax, sync) = served_elsewhere().await;
    let owner = site.owner().await;
    let (ann, ann_pid) = site.member(&owner, "Ann").await;
    let (bob, bob_pid) = site.member(&owner, "Bob").await;
    let mut anns = Vec::new();
    for t in ["One", "Two", "Three"] {
        let aid = site.artifact(t).await;
        site.share(&owner, &aid, &ann_pid).await;
        let (s, src) = site.code(&ann, &aid, json!({"partitioned": true})).await;
        assert_eq!(s, 200);
        let cookie = redeem_on(&site, &clax, &aid, &src)
            .await
            .expect("it redeems");
        anns.push((aid, cookie));
    }
    let bobs = site.artifact("Four").await;
    site.share(&owner, &bobs, &bob_pid).await;
    let (_, src) = site.code(&bob, &bobs, json!({"partitioned": true})).await;
    let bob_cookie = redeem_on(&site, &clax, &bobs, &src)
        .await
        .expect("it redeems");
    sync.flush(&site.ts.state).await;
    sites.sent.lock().unwrap().clear();
    let (s, _) = site
        .send(
            &ann,
            reqwest::Method::POST,
            "/api/hosted/signout",
            json!({}),
        )
        .await;
    assert!(s == 200 || s == 204, "{s}");
    sync.flush(&site.ts.state).await;
    {
        let sent = sites.sent.lock().unwrap();
        let mut to: Vec<&str> = sent.iter().map(|(c, _)| c.artifact.as_str()).collect();
        to.sort_unstable();
        let mut want: Vec<&str> = anns.iter().map(|(a, _)| a.as_str()).collect();
        want.sort_unstable();
        assert_eq!(to, want, "Ann's three, once each, and not Bob's");
        for (c, _) in sent.iter() {
            assert!(
                c.rows
                    .iter()
                    .all(|r| r.tables.iter().all(|t| t.table != "artifacts")),
                "the holder's rows alone"
            );
        }
    }
    for (aid, cookie) in &anns {
        assert_eq!(
            answer_of(&site, &clax, aid, "/", cookie).await.0,
            401,
            "{aid}"
        );
    }
    assert_eq!(
        answer_of(&site, &clax, &bobs, "/", &bob_cookie).await.0,
        200
    );
    assert!(!sync.behind());
}

/// An app host room socket of `b`'s hosted browser session on `aid`, held
/// by its clax's own server (`sites`): decided by the instance, which
/// admits the session there as it answers a clax's
/// `POST /_internal/clax/room` (crates/clax-worker/src/clax.rs), then
/// opened on that server's own rooms for the caller it decided.
async fn app_room_on_clax(
    site: &Site,
    sites: &ObjectSites,
    aid: &str,
    b: &Browser,
    peer: &str,
) -> clax_server::routes::room::RoomSocket {
    use clax_server::routes::room::{RoomDecision, RoomSocket, readmit};
    let instance = &site.ts.state;
    let hash = clax_core::secret::sha256_hex(b.cookie.as_ref().unwrap());
    let creds = clax_http::identity::SocketCredentials {
        session: Some(hash.clone()),
        ..Default::default()
    };
    let admitted = readmit(instance, aid, peer, &creds, None)
        .await
        .expect("the instance lets the session in");
    let decision = RoomDecision::of(admitted, creds);
    assert_eq!(decision.session.as_deref(), Some(hash.as_str()));
    let id = clax_core::ArtifactId::parse(aid).unwrap();
    clax_http::site_host::admit_room(instance, &id, &hash)
        .await
        .unwrap();
    let Ok((room, first)) =
        RoomSocket::open_decided(sites.clax.get().unwrap(), aid, decision, &[]).await
    else {
        panic!("the socket opens on the clax's server");
    };
    assert!(first[0].contains("welcome"), "{first:?}");
    room
}

/// What a clax's own server does with a room socket's pending steps after
/// a change it took in (`Instance::settle`,
/// crates/clax-worker/src/instance.rs): the close it sends, if any; a
/// socket that asked to be checked again and no longer stays is closed
/// `revoked`.
async fn settled(
    room: &mut clax_server::routes::room::RoomSocket,
    s: &clax_http::state::AppState,
) -> Option<(u16, String)> {
    use clax_server::routes::room::RoomStep;
    let mut recheck = None;
    for step in room.drain() {
        match step {
            RoomStep::Close(code, reason) => return Some((code, reason.to_string())),
            RoomStep::Recheck(c) => recheck = Some(c),
            RoomStep::Send(_) => {}
        }
    }
    match recheck {
        Some(c) if !c.stays(s).await => Some((REVOKED.0, REVOKED.1.to_string())),
        _ => None,
    }
}

/// An app host room socket on a clax's own server, of a hosted browser
/// session that minted no site code there, closes `revoked` when that
/// session signs out, when its person's share is removed and when its
/// person is revoked, as the daemon's does
/// (`a_public_host_room_socket_closes_when_its_session_stops_reading`),
/// and no one else's does.
#[tokio::test]
async fn an_app_host_room_socket_on_a_clax_closes_when_its_session_stops_reading() {
    let (site, sites, _clax, sync) = served_elsewhere().await;
    let owner = site.owner().await;
    let aid = site.room_artifact("Board").await;
    let (sam, sam_pid) = site.member(&owner, "Sam").await;
    let (ann, ann_pid) = site.member(&owner, "Ann").await;
    let (bob, bob_pid) = site.member(&owner, "Bob").await;
    site.share(&owner, &aid, &sam_pid).await;
    let anns = site.share(&owner, &aid, &ann_pid).await;
    site.share(&owner, &aid, &bob_pid).await;
    let instance = &site.ts.state;
    sync.flush(instance).await;
    let clax = sites.clax.get().unwrap();
    let mut sams = app_room_on_clax(&site, &sites, &aid, &sam, "000000000000000s").await;
    let mut ann_room = app_room_on_clax(&site, &sites, &aid, &ann, "000000000000000a").await;
    let mut bobs = app_room_on_clax(&site, &sites, &aid, &bob, "000000000000000b").await;
    let revoked = Some((REVOKED.0, REVOKED.1.to_string()));
    // Sam signs out.
    let (s, _) = site
        .send(
            &sam,
            reqwest::Method::POST,
            "/api/hosted/signout",
            json!({}),
        )
        .await;
    assert_eq!(s, 204);
    sync.flush(instance).await;
    assert_eq!(settled(&mut sams, clax).await, revoked, "Sam signed out");
    assert_eq!(settled(&mut ann_room, clax).await, None);
    assert_eq!(settled(&mut bobs, clax).await, None);
    // Ann's share is removed.
    let (s, _) = site
        .send(
            &owner,
            reqwest::Method::DELETE,
            &format!("/api/hosted/artifacts/{aid}/shares/{anns}"),
            Value::Null,
        )
        .await;
    assert_eq!(s, 200);
    sync.flush(instance).await;
    assert_eq!(
        settled(&mut ann_room, clax).await,
        revoked,
        "Ann's share removed"
    );
    assert_eq!(settled(&mut bobs, clax).await, None);
    // Bob is revoked.
    let (s, v) = site
        .send(
            &owner,
            reqwest::Method::DELETE,
            &format!("/api/people/{bob_pid}"),
            Value::Null,
        )
        .await;
    assert_eq!(s, 200, "{v}");
    sync.flush(instance).await;
    assert_eq!(settled(&mut bobs, clax).await, revoked, "Bob revoked");
    assert!(!sync.behind());
}

/// `GET /_clax/api/whoami` on `aid`'s site host through `router` with
/// visitor cookie `visitor` (none: no cookie): the visitor cookie it sets,
/// if any, and the caller's ID.
async fn visitor_whoami(
    site: &Site,
    router: &axum::Router,
    aid: &str,
    visitor: Option<&str>,
) -> (Option<String>, String) {
    use tower::ServiceExt as _;
    let host = site.site_host(aid);
    let mut req = axum::http::Request::get("/_clax/api/whoami")
        .header("host", &host)
        .header("origin", format!("http://{host}"));
    if let Some(v) = visitor {
        req = req.header("cookie", format!("clax_visitor={v}"));
    }
    let res = router
        .clone()
        .oneshot(req.body(axum::body::Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let set = res
        .headers()
        .get_all("set-cookie")
        .iter()
        .map(|c| c.to_str().unwrap())
        .find_map(|c| c.strip_prefix("clax_visitor="))
        .map(|c| c.split(';').next().unwrap().to_string());
    let body = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    let v: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["kind"], "visitor", "{v}");
    (set, v["id"].as_str().unwrap().to_string())
}

/// A clax's server holding the visitor keys and not the owner's token
/// takes the visitor secrets the instance minted, and the instance takes
/// its, each naming the same visitor ID on both.
#[tokio::test]
async fn a_visitor_is_the_same_on_the_instance_and_on_a_clax_holding_only_its_keys() {
    let (site, _sites, clax, sync) = served_elsewhere().await;
    let _owner = site.owner().await;
    let aid = site.artifact("Open plan").await;
    let id = clax_core::ArtifactId::parse(&aid).unwrap();
    site.ts.store.set_site_open_to_world(&id, true).unwrap();
    site.ts.state.events.publish(clax_core::Event::SiteRows {
        artifact_id: aid.clone(),
    });
    sync.flush(&site.ts.state).await;
    let instance = clax_server::router::build_router(site.ts.state.clone());
    for (mints, takes) in [(&instance, &clax), (&clax, &instance)] {
        let (set, minted_id) = visitor_whoami(&site, mints, &aid, None).await;
        let secret = set.expect("the first runtime call sets the visitor cookie");
        let (again, taken_id) = visitor_whoami(&site, takes, &aid, Some(&secret)).await;
        assert_eq!(again, None, "the secret is taken, not replaced");
        assert_eq!(taken_id, minted_id, "one visitor on both");
    }
}

/// On a daemon whose own store serves every site, a code is minted as
/// ever: nothing is handed off and nothing admitted.
#[tokio::test]
async fn a_code_for_a_site_served_here_hands_nothing_off() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let (_, src) = site.code(&owner, &aid, json!({})).await;
    let cookie = site.session(&aid, &src).await;
    assert_eq!(site.on_site(&aid, "/", Some(&cookie)).await.status(), 200);
    assert!(site.ts.store.clax_admissions(None).unwrap().is_empty());
}

/// A write whose path names no site row and that published no event the
/// sync heard before (a metadata edit, an asset uploaded or deleted, as
/// `/mcp`'s tools make them through the router in-process) reaches a site
/// served elsewhere at the next flush: its route publishes
/// `Event::SiteRows`, and no request path is matched.
#[tokio::test]
async fn a_write_that_publishes_no_other_event_reaches_a_site_served_elsewhere() {
    let (site, _sites, clax, sync) = served_elsewhere().await;
    let _owner = site.owner().await;
    let aid = site.artifact("Open plan").await;
    let id = clax_core::ArtifactId::parse(&aid).unwrap();
    site.ts.store.set_site_open_to_world(&id, true).unwrap();
    site.ts.state.events.publish(clax_core::Event::SiteRows {
        artifact_id: aid.clone(),
    });
    sync.flush(&site.ts.state).await;
    let title_there = |body: &[u8]| -> String {
        let v: Value = serde_json::from_slice(body).unwrap();
        v["artifact"]["title"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    };
    let (_, _, body) = answer_of(&site, &clax, &aid, "/_clax/api/artifact", "").await;
    assert_eq!(title_there(&body), "Open plan");
    // Through the router, as a tool call reaches it: no request is heard.
    let r = site
        .ts
        .authed(
            site.ts
                .client
                .patch(format!("{}/api/artifacts/{aid}", site.ts.base)),
        )
        .json(&json!({"title": "Open plan, renamed"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200, "{}", r.text().await.unwrap());
    let asset = site
        .ts
        .upload_asset(&aid, "notes.txt", "text/plain", b"notes".to_vec())
        .await["asset"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    sync.flush(&site.ts.state).await;
    let (_, _, body) = answer_of(&site, &clax, &aid, "/_clax/api/artifact", "").await;
    assert_eq!(
        title_there(&body),
        "Open plan, renamed",
        "the metadata edit"
    );
    let blob = format!("/_clax/blob/{asset}");
    assert_eq!(
        answer_of(&site, &clax, &aid, &blob, "").await.0,
        200,
        "the asset uploaded"
    );
    let r = site
        .ts
        .authed(site.ts.client.delete(format!(
            "{}/api/artifacts/{aid}/assets/{asset}",
            site.ts.base
        )))
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success(), "{}", r.status());
    sync.flush(&site.ts.state).await;
    assert_eq!(
        answer_of(&site, &clax, &aid, &blob, "").await.0,
        404,
        "the asset deleted"
    );
    assert!(!sync.behind());
}

/// A request through `router` on `aid`'s site host, from its own origin,
/// with site cookie `cookie`: its status and body.
async fn on_clax(
    site: &Site,
    router: &axum::Router,
    aid: &str,
    method: &str,
    path: &str,
    cookie: &str,
    body: Option<(&str, Vec<u8>)>,
) -> (u16, Vec<u8>) {
    use tower::ServiceExt as _;
    let host = site.site_host(aid);
    let mut req = axum::http::Request::builder()
        .method(method)
        .uri(path)
        .header("host", &host)
        .header("origin", format!("http://{host}"))
        .header("cookie", cookie)
        .extension(axum::extract::ConnectInfo(clax_http::auth::Conn {
            peer: std::net::SocketAddr::from(([127, 0, 0, 1], 50_000)),
            local: site.ts.addr,
        }));
    let body = match body {
        Some((ty, bytes)) => {
            req = req.header("content-type", ty);
            axum::body::Body::from(bytes)
        }
        None => axum::body::Body::empty(),
    };
    let res = router
        .clone()
        .oneshot(req.body(body).unwrap())
        .await
        .unwrap();
    let status = res.status().as_u16();
    let bytes = axum::body::to_bytes(res.into_body(), 64 << 20)
        .await
        .unwrap()
        .to_vec();
    (status, bytes)
}

/// The owner's artifact `title` declaring `db`, and the owner's site
/// session on it served elsewhere (through `clax`).
async fn owners_db_site(
    site: &Site,
    owner: &Browser,
    clax: &axum::Router,
    title: &str,
) -> (String, String) {
    let r = site
        .ts
        .authed(
            site.ts
                .client
                .post(format!("{}/api/artifacts", site.ts.base)),
        )
        .json(
            &json!({"contract": "clax@1.0", "title": title, "capabilities": {"db": {}},
            "files": {"index.html": {"content": format!("<h1>{title}</h1>"), "encoding": "utf8"}}}),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 201);
    let aid = r.json::<Value>().await.unwrap()["artifact"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (s, src) = site.code(owner, &aid, json!({"partitioned": true})).await;
    assert_eq!(s, 200);
    let cookie = redeem_on(site, clax, &aid, &src).await.expect("it redeems");
    (aid, cookie)
}

/// A page's document write on a site served elsewhere reaches the
/// instance once the clax's server tells it (`clax_link::docs_changed`):
/// the instance's bus carries the `doc` event, and its history the write's
/// audit record, which the clax's own store never holds.
#[tokio::test]
async fn a_pages_document_write_on_a_site_served_elsewhere_reaches_the_instance() {
    let (site, sites, clax, sync) = served_elsewhere().await;
    let owner = site.owner().await;
    let (aid, cookie) = owners_db_site(&site, &owner, &clax, "Notes").await;
    sync.flush(&site.ts.state).await;
    let id = clax_core::ArtifactId::parse(&aid).unwrap();
    let clax_state = sites.clax.get().unwrap();
    let heard = clax_http::clax_link::DocsHeard::new(&clax_state.events, &aid);
    let mut instance_bus = site.ts.state.events.subscribe();
    let (s, b) = on_clax(
        &site,
        &clax,
        &aid,
        "PUT",
        "/_clax/api/docs/notes/n1",
        &cookie,
        Some(("application/json", br#"{"data": {"t": 1}}"#.to_vec())),
    )
    .await;
    assert_eq!(s, 200, "{}", String::from_utf8_lossy(&b));
    let changes = heard.take();
    assert_eq!(
        changes.iter().map(|c| c.path.as_str()).collect::<Vec<_>>(),
        ["notes/n1"]
    );
    let doc_writes = |st: &clax_store::Store| {
        st.events_after(0, 1000)
            .unwrap()
            .into_iter()
            .filter(|r| r.kind == "doc.write" && r.ids.artifact.as_deref() == Some(aid.as_str()))
            .count()
    };
    assert_eq!(
        doc_writes(&clax_state.store),
        0,
        "the clax's store keeps no copy"
    );
    assert_eq!(doc_writes(&site.ts.store), 0, "not told yet");
    clax_http::clax_link::docs_changed(&site.ts.state, &id, changes)
        .await
        .unwrap();
    let mut heard_there = Vec::new();
    while let Ok(e) = instance_bus.try_recv() {
        if let clax_core::Event::Doc {
            artifact_id, path, ..
        } = e.event
        {
            heard_there.push((artifact_id, path));
        }
    }
    assert_eq!(heard_there, [(aid.clone(), "notes/n1".to_string())]);
    assert_eq!(
        doc_writes(&site.ts.store),
        1,
        "the instance's history holds it"
    );
    clax_http::clax_link::docs_changed(&site.ts.state, &id, Vec::new())
        .await
        .unwrap();
    assert_eq!(doc_writes(&site.ts.store), 1, "once");
}

/// A page's asset upload and deletion on a site served elsewhere are
/// handed to the instance (`clax_link::InstanceLink`), which keeps the
/// asset; its copy is back on the clax's server before the answer, so the
/// page's next list has it; and another site's caller or host is refused
/// there.
#[tokio::test]
async fn a_pages_asset_writes_on_a_site_served_elsewhere_are_the_instances() {
    let (site, sites, clax, sync) = served_elsewhere().await;
    let owner = site.owner().await;
    let (aid, cookie) = owners_db_site(&site, &owner, &clax, "Album").await;
    sync.flush(&site.ts.state).await;
    let id = clax_core::ArtifactId::parse(&aid).unwrap();
    let boundary = "XboundaryX";
    let form = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"n.txt\"\r\nContent-Type: text/plain\r\n\r\nnotes\r\n--{boundary}--\r\n"
    );
    let ty = format!("multipart/form-data; boundary={boundary}");
    let (s, b) = on_clax(
        &site,
        &clax,
        &aid,
        "POST",
        "/_clax/api/assets",
        &cookie,
        Some((&ty, form.into_bytes())),
    )
    .await;
    assert_eq!(s, 201, "{}", String::from_utf8_lossy(&b));
    let asset = serde_json::from_slice::<Value>(&b).unwrap()["asset"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        site.ts.store.list_assets(&id).unwrap().len(),
        1,
        "the instance keeps it"
    );
    let (s, b) = on_clax(
        &site,
        &clax,
        &aid,
        "GET",
        "/_clax/api/assets",
        &cookie,
        None,
    )
    .await;
    assert_eq!(s, 200);
    let listed = serde_json::from_slice::<Value>(&b).unwrap();
    assert_eq!(listed["assets"][0]["id"], asset.as_str(), "{listed}");
    let (s, _) = on_clax(
        &site,
        &clax,
        &aid,
        "GET",
        &format!("/_clax/blob/{asset}"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(s, 200, "its bytes are served there");
    let (s, _) = on_clax(
        &site,
        &clax,
        &aid,
        "DELETE",
        &format!("/_clax/api/assets/{asset}"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(s, 204);
    assert!(site.ts.store.list_assets(&id).unwrap().is_empty());
    let (_, b) = on_clax(
        &site,
        &clax,
        &aid,
        "GET",
        "/_clax/api/assets",
        &cookie,
        None,
    )
    .await;
    assert_eq!(
        serde_json::from_slice::<Value>(&b).unwrap()["assets"],
        json!([])
    );
    let handing = sites.handing.get().unwrap();
    assert_eq!(
        *handing.handed.lock().unwrap(),
        [
            "POST /_clax/api/assets".to_string(),
            format!("DELETE /_clax/api/assets/{asset}"),
        ],
        "only the writes were handed over"
    );
    // The instance serves a handed request on the named artifact's own
    // site alone, for a caller who reads it now.
    let other = site.artifact("Elsewhere").await;
    let req = |host: String| {
        axum::http::Request::builder()
            .method("DELETE")
            .uri("/_clax/api/assets/01J0000000000000000000000A")
            .header("host", host)
            .body(axum::body::Body::empty())
            .unwrap()
    };
    let owner_caller =
        clax_http::site_access::SiteCaller::Holder(clax_store::site_sessions::Holder::Owner);
    let res = clax_server::routes::site::serve_handed(
        &handing.router,
        &site.ts.state,
        &id,
        owner_caller.clone(),
        req(site.site_host(&other)),
    )
    .await;
    assert_eq!(res.status(), 403, "another artifact's site host");
    let stranger = clax_http::site_access::SiteCaller::Holder(
        clax_store::site_sessions::Holder::Person("u_00000000000000000000zz".into()),
    );
    let res = clax_server::routes::site::serve_handed(
        &handing.router,
        &site.ts.state,
        &id,
        stranger,
        req(site.site_host(&aid)),
    )
    .await;
    assert_eq!(res.status(), 403, "a caller who does not read it");
    let res = clax_server::routes::site::serve_handed(
        &handing.router,
        &site.ts.state,
        &id,
        owner_caller,
        axum::http::Request::builder()
            .method("PUT")
            .uri("/_clax/api/docs/notes/n1")
            .header("host", site.site_host(&aid))
            .body(axum::body::Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), 404, "a request no clax hands over");
}

/// A page's read of its artifact on a site served elsewhere is handed to
/// the instance, and its answer carries the site's headers once, as the
/// instance's own site host gives them: the clax's site layer adds no
/// second policy to the one the instance's set.
#[tokio::test]
async fn a_pages_artifact_read_on_a_site_served_elsewhere_is_the_instances_once() {
    let (site, sites, clax, _sync) = served_elsewhere().await;
    let owner = site.owner().await;
    let (aid, cookie) = owners_db_site(&site, &owner, &clax, "Ledger").await;
    let (status, headers, body) =
        answer_of(&site, &clax, &aid, "/_clax/api/artifact", &cookie).await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    let v: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["artifact"]["id"], aid);
    assert_eq!(
        sites
            .handing
            .get()
            .unwrap()
            .handed
            .lock()
            .unwrap()
            .as_slice(),
        ["GET /_clax/api/artifact"]
    );
    let csp = headers[1].clone().unwrap_or_default();
    assert_eq!(csp.lines().count(), 1, "one policy: {csp}");
}

/// An agent's draft revision, which only the instance holds, is served on
/// a site served elsewhere through the instance.
#[tokio::test]
async fn a_draft_on_a_site_served_elsewhere_is_served_by_the_instance() {
    let (site, sites, clax, sync) = served_elsewhere().await;
    let owner = site.owner().await;
    let sid = site.ts.register_session("claude", "h1").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let r = site
        .ts
        .authed(
            site.ts
                .client
                .post(format!("{}/api/artifacts", site.ts.base)),
        )
        .header("x-clax-session", &sid)
        .json(&json!({"contract": "clax@1.0", "title": "Plan",
            "files": {"index.html": {"content": "<h1>Plan</h1>", "encoding": "utf8"}}}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 201);
    let aid = r.json::<Value>().await.unwrap()["artifact"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let r = site
        .ts
        .authed(
            site.ts
                .client
                .put(format!("{}/api/sessions/{sid}/drafts/{aid}", site.ts.base)),
        )
        .json(&json!({"files": {"index.html": {"content": "<h1>Plan, drafted</h1>", "encoding": "utf8"}}}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200, "{}", r.text().await.unwrap());
    let (s, listed) = site
        .send(
            &owner,
            reqwest::Method::GET,
            &format!("/api/artifacts/{aid}/drafts"),
            Value::Null,
        )
        .await;
    assert_eq!(s, 200, "{listed}");
    let d = &listed["drafts"][0];
    let url = format!(
        "/_clax/draft/{}/{}/",
        d["agent"].as_str().unwrap(),
        d["token"].as_str().unwrap()
    );
    sync.flush(&site.ts.state).await;
    let (s, src) = site.code(&owner, &aid, json!({"partitioned": true})).await;
    assert_eq!(s, 200);
    let cookie = redeem_on(&site, &clax, &aid, &src)
        .await
        .expect("it redeems");
    let (s, b) = on_clax(&site, &clax, &aid, "GET", &url, &cookie, None).await;
    assert_eq!(s, 200, "{}", String::from_utf8_lossy(&b));
    assert!(String::from_utf8_lossy(&b).contains("Plan, drafted"));
    assert_eq!(
        *sites.handing.get().unwrap().handed.lock().unwrap(),
        [format!("GET {url}")]
    );
}

#[tokio::test]
async fn turning_the_link_off_closes_a_link_viewers_room_socket() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.room_artifact("Board").await;
    let link = format!("/api/hosted/artifacts/{aid}/link");
    let set = |access: Value| {
        site.send(
            &owner,
            reqwest::Method::PUT,
            &link,
            json!({"access": access}),
        )
    };
    let (s, v) = set(json!("viewer")).await;
    assert_eq!(s, 200, "{v}");
    let viewer_cookie = site.site_cookie(&Browser::default(), &aid).await;
    let mut viewers = site
        .holder_room(&aid, &viewer_cookie, "000000000000000l")
        .await;
    let owner_cookie = site.site_cookie(&owner, &aid).await;
    let mut owners = site
        .holder_room(&aid, &owner_cookie, "000000000000000o")
        .await;
    // A change that keeps the link leaves the link viewer's socket open.
    assert_eq!(set(json!("commenter")).await.0, 200);
    stays_open(&mut viewers).await;
    assert_eq!(set(Value::Null).await.0, 200);
    let (code, reason) = closed(&mut viewers).await;
    assert_eq!((code, reason.as_str()), REVOKED);
    stays_open(&mut owners).await;
}

#[tokio::test]
async fn signing_out_closes_the_room_sockets_of_the_browsers_site_sessions() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.room_artifact("Board").await;
    let (sam, sam_pid) = site.member(&owner, "Sam").await;
    site.share(&owner, &aid, &sam_pid).await;
    let sam_cookie = site.site_cookie(&sam, &aid).await;
    let mut sams = site
        .holder_room(&aid, &sam_cookie, "000000000000000s")
        .await;
    let owner_cookie = site.site_cookie(&owner, &aid).await;
    let mut owners = site
        .holder_room(&aid, &owner_cookie, "000000000000000o")
        .await;
    let (s, _) = site
        .send(
            &owner,
            reqwest::Method::POST,
            "/api/hosted/signout",
            json!({}),
        )
        .await;
    assert_eq!(s, 204);
    let (code, reason) = closed(&mut owners).await;
    assert_eq!((code, reason.as_str()), REVOKED);
    stays_open(&mut sams).await;
}

#[tokio::test]
async fn removing_a_person_closes_their_room_socket() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.room_artifact("Board").await;
    let (sam, sam_pid) = site.member(&owner, "Sam").await;
    site.share(&owner, &aid, &sam_pid).await;
    let sam_cookie = site.site_cookie(&sam, &aid).await;
    let mut sams = site
        .holder_room(&aid, &sam_cookie, "000000000000000s")
        .await;
    let owner_cookie = site.site_cookie(&owner, &aid).await;
    let mut owners = site
        .holder_room(&aid, &owner_cookie, "000000000000000o")
        .await;
    let (s, v) = site
        .send(
            &owner,
            reqwest::Method::DELETE,
            &format!("/api/people/{sam_pid}"),
            Value::Null,
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let (code, reason) = closed(&mut sams).await;
    assert_eq!((code, reason.as_str()), REVOKED);
    stays_open(&mut owners).await;
}

/// Narrowing a person's rights takes away what their old rights let them
/// read: their room socket on its site closes. (On a hosted Clax an invite
/// makes a new person only; a person's rights change in People.)
#[tokio::test]
async fn narrowing_a_persons_rights_closes_their_room_socket() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.room_artifact("Board").await;
    let (sam, sam_pid) = site.member(&owner, "Sam").await;
    let rights_at = format!("/api/people/{sam_pid}/rights");
    let set_rights = |rights: Value| {
        site.send(
            &owner,
            reqwest::Method::PUT,
            &rights_at,
            json!({"rights": rights}),
        )
    };
    let reads = json!({"type": "clax-artifacts", "actions": ["read"], "locations": ["*"]});
    let (s, v) = set_rights(json!([reads])).await;
    assert_eq!(s, 200, "{v}");
    let sam_cookie = site.site_cookie(&sam, &aid).await;
    let mut sams = site
        .holder_room(&aid, &sam_cookie, "000000000000000s")
        .await;
    let owner_cookie = site.site_cookie(&owner, &aid).await;
    let mut owners = site
        .holder_room(&aid, &owner_cookie, "000000000000000o")
        .await;
    let (s, v) = set_rights(json!([])).await;
    assert_eq!(s, 200, "{v}");
    let (code, reason) = closed(&mut sams).await;
    assert_eq!((code, reason.as_str()), REVOKED);
    stays_open(&mut owners).await;
}

/// On a hosted Clax a person reads a site only from a browser that redeemed
/// their invite (or signed in another way that keeps them a person), so
/// revoking that invite afterwards changes nothing: the invite is used, the
/// person stays one, and the room socket the revocation has checked again
/// stays open.
#[tokio::test]
async fn revoking_a_redeemed_invite_leaves_its_persons_room_socket_open() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.room_artifact("Board").await;
    let (sam, sam_pid) = site.member(&owner, "Sam").await;
    site.share(&owner, &aid, &sam_pid).await;
    let sam_cookie = site.site_cookie(&sam, &aid).await;
    let mut sams = site
        .holder_room(&aid, &sam_cookie, "000000000000000s")
        .await;
    let (s, v) = site
        .send(
            &owner,
            reqwest::Method::GET,
            "/api/people/invites",
            Value::Null,
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let invites = v["invites"].as_array().unwrap();
    let sams_invite = invites
        .iter()
        .find(|i| i["person"]["public_id"] == sam_pid.as_str())
        .unwrap_or_else(|| panic!("{v}"));
    let (s, v) = site
        .send(
            &owner,
            reqwest::Method::DELETE,
            &format!(
                "/api/people/invites/{}",
                sams_invite["id"].as_str().unwrap()
            ),
            Value::Null,
        )
        .await;
    assert_eq!(s, 200, "{v}");
    assert!(v["invite"]["used_at"].is_string(), "{v}");
    assert!(
        v["invite"]["revoked_at"].is_null(),
        "used, so unchanged: {v}"
    );
    stays_open(&mut sams).await;
}

/// A site room socket in use renews its site session, so it outlives the
/// session's hour counted from its opening: an unrelated access change
/// past that hour leaves it open, while one opened as long ago and unused
/// since closes; the holder losing the right still closes it.
#[tokio::test]
async fn a_site_room_socket_in_use_outlives_its_sessions_first_hour() {
    use clax_store::site_sessions::{SITE_SESSION_RENEW_SECS, SITE_SESSION_TTL_SECS};
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.room_artifact("Board").await;
    let (sam, sam_pid) = site.member(&owner, "Sam").await;
    let (mia, _) = site.member(&owner, "Mia").await;
    let share = site.share(&owner, &aid, &sam_pid).await;
    let sam_cookie = site.site_cookie(&sam, &aid).await;
    let mut sams = site
        .holder_room(&aid, &sam_cookie, "000000000000000s")
        .await;
    let owner_cookie = site.site_cookie(&owner, &aid).await;
    let mut owners = site
        .holder_room(&aid, &owner_cookie, "000000000000000o")
        .await;
    // Sam's page sends messages through the hour; the owner's sends none.
    for _ in 0..(SITE_SESSION_TTL_SECS / SITE_SESSION_RENEW_SECS) {
        site.clock.advance(SITE_SESSION_RENEW_SECS);
        stays_open(&mut sams).await;
    }
    site.clock.advance(SITE_SESSION_RENEW_SECS);
    // Someone else signing out asks every holder's socket to be checked.
    let (s, _) = site
        .send(
            &mia,
            reqwest::Method::POST,
            "/api/hosted/signout",
            json!({}),
        )
        .await;
    assert_eq!(s, 204);
    stays_open(&mut sams).await;
    let (code, reason) = closed(&mut owners).await;
    assert_eq!(
        (code, reason.as_str()),
        REVOKED,
        "the unused session expired"
    );
    let (s, _) = site
        .send(
            &owner,
            reqwest::Method::DELETE,
            &format!("/api/hosted/artifacts/{aid}/shares/{share}"),
            Value::Null,
        )
        .await;
    assert_eq!(s, 200);
    let (code, reason) = closed(&mut sams).await;
    assert_eq!((code, reason.as_str()), REVOKED);
}

/// A site's room socket as a Durable Object holds it
/// (`clax_server::routes::room::RoomSocket`, reopened after a wake by
/// `room::reopen` from the site credentials its attachment keeps): it
/// reopens as its holder while they read the artifact, and asks to be
/// checked again when who may read changes, after which it neither stays
/// nor reopens.
#[tokio::test]
async fn a_kept_site_room_socket_reopens_as_its_holder_while_they_read() {
    use clax_http::identity::SocketCredentials;
    use clax_http::site_access::SiteCredentials;
    use clax_server::routes::room::{self, RoomStep};
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.room_artifact("Board").await;
    let (sam, sam_pid) = site.member(&owner, "Sam").await;
    let share = site.share(&owner, &aid, &sam_pid).await;
    let kept = |cookie: &str| {
        let value = cookie.split_once('=').unwrap().1;
        SiteCredentials::Session(clax_core::secret::sha256_hex(value))
    };
    let sams = kept(&site.site_cookie(&sam, &aid).await);
    let owners = kept(&site.site_cookie(&owner, &aid).await);
    let s = &site.ts.state;
    // What the site API's room route keeps beside them: no hosted session
    // and no viewer cookie (the owner's would carry the token's tag).
    let none = SocketCredentials::default();
    let Some(Ok((mut sam_room, first))) =
        room::reopen(s, &aid, "000000000000000s", &[], &none, Some(&sams)).await
    else {
        panic!("Sam's socket reopens");
    };
    assert!(first[0].contains("welcome"), "{first:?}");
    assert_eq!(sam_room.site(), Some(&sams));
    let Some(Ok((mut owner_room, _))) =
        room::reopen(s, &aid, "000000000000000o", &[], &none, Some(&owners)).await
    else {
        panic!("the owner's socket reopens");
    };
    // A session that is not one, or another artifact's, reopens nothing.
    let other = site.room_artifact("Other").await;
    let forged = SiteCredentials::Session("0".repeat(64));
    for (a, c) in [(&aid, &forged), (&other, &sams)] {
        assert!(
            room::reopen(s, a, "000000000000000f", &[], &none, Some(c))
                .await
                .is_none()
        );
    }
    let (st, _) = site
        .send(
            &owner,
            reqwest::Method::DELETE,
            &format!("/api/hosted/artifacts/{aid}/shares/{share}"),
            Value::Null,
        )
        .await;
    assert_eq!(st, 200);
    let recheck = |steps: Vec<RoomStep>| {
        steps.into_iter().find_map(|s| match s {
            RoomStep::Recheck(c) => Some(c),
            _ => None,
        })
    };
    let sam_check = recheck(sam_room.drain()).expect("Sam's socket asks to be checked");
    assert!(!sam_check.stays(s).await, "Sam no longer reads it");
    let owner_check = recheck(owner_room.drain()).expect("the owner's socket asks too");
    assert!(owner_check.stays(s).await, "the owner still reads it");
    assert!(
        room::reopen(s, &aid, "000000000000000s", &[], &none, Some(&sams))
            .await
            .is_none(),
        "after a wake Sam's socket stays closed"
    );
}

#[tokio::test]
async fn a_kept_visitor_room_socket_reopens_while_the_site_is_open_to_the_world() {
    use clax_http::identity::SocketCredentials;
    use clax_http::site_access::SiteCredentials;
    use clax_server::routes::room::{self, RoomStep};
    let site = Site::new().await;
    let owner = site.owner().await;
    let (aid, _) = site.guestbook().await;
    site.site_access(&owner, &aid, "world").await;
    let me: Value = site
        .visitor_api(&aid, reqwest::Method::GET, "whoami", None)
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(me["kind"], "visitor", "{me}");
    let kept = SiteCredentials::Visitor(me["id"].as_str().unwrap().to_string());
    let s = &site.ts.state;
    let none = SocketCredentials::default();
    let Some(Ok((mut socket, _))) =
        room::reopen(s, &aid, "000000000000000v", &[], &none, Some(&kept)).await
    else {
        panic!("the visitor's socket reopens");
    };
    // Who may read changing elsewhere asks nothing of a visitor's socket.
    let (sam, _) = site.member(&owner, "Sam").await;
    let (st, _) = site
        .send(
            &sam,
            reqwest::Method::POST,
            "/api/hosted/signout",
            json!({}),
        )
        .await;
    assert_eq!(st, 204);
    assert!(
        !socket
            .drain()
            .iter()
            .any(|s| matches!(s, RoomStep::Recheck(_) | RoomStep::Close(..)))
    );
    site.site_access(&owner, &aid, "private").await;
    assert!(socket.drain().contains(&RoomStep::Close(4403, "revoked")));
    assert!(
        room::reopen(s, &aid, "000000000000000v", &[], &none, Some(&kept))
            .await
            .is_none(),
        "closed to the world, it reopens no visitor's socket"
    );
}

// The reach rule on a hosted Clax: the owner is a person with extra powers,
// never universal access, so another person's site opens to them only as
// the artifacts shared with them, or open by their link, do.

impl Site {
    /// An artifact person `b` starts in their browser (the gallery's New):
    /// theirs, beyond the owner's reach.
    async fn made_by(&self, b: &Browser, title: &str) -> String {
        let (s, v) = self
            .send(
                b,
                reqwest::Method::POST,
                "/api/artifacts:new",
                json!({"title": title, "brief": "x"}),
            )
            .await;
        assert_eq!(s, 201, "{v}");
        v["artifact"]["id"].as_str().unwrap().to_string()
    }

    /// `b`'s public ID.
    async fn pid(&self, b: &Browser) -> String {
        let (_, me) = self
            .send(b, reqwest::Method::GET, "/api/hosted/me", Value::Null)
            .await;
        me["person"]["public_id"].as_str().unwrap().to_string()
    }

    /// A site API request on `aid`'s host from its own origin, with site
    /// cookie `cookie`.
    async fn site_api(
        &self,
        aid: &str,
        cookie: &str,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
    ) -> (u16, Value) {
        let mut r = self
            .raw
            .request(method, format!("{}/_clax/api/{path}", self.ts.base))
            .header(HOST, self.site_host(aid))
            .header(ORIGIN, format!("http://{}", self.site_host(aid)))
            .header(COOKIE, cookie);
        if let Some(b) = body {
            r = r.json(&b);
        }
        let res = r.send().await.unwrap();
        let s = res.status().as_u16();
        (s, res.json().await.unwrap_or(Value::Null))
    }
}

#[tokio::test]
async fn the_owner_signs_in_to_no_site_of_another_persons_page() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let (mia, _) = site.member(&owner, "Mia").await;
    let mias = site.made_by(&mia, "Mia's plan").await;
    // Mia signs in to her own site.
    let (s, _) = site.code(&mia, &mias, json!({})).await;
    assert_eq!(s, 200);
    // The owner's browser and the owner's token mint no code for it.
    let (s, _) = site.code(&owner, &mias, json!({})).await;
    assert_eq!(s, 404);
    let r = site
        .ts
        .authed(
            site.ts
                .client
                .post(format!("{}/api/artifacts/{mias}/site-code", site.ts.base)),
        )
        .header(HOST, site.public_host())
        .header(ORIGIN, &site.origin)
        .json(&json!({"state": STATE}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 404);
    // A top-level visit is sent to the page, which is not there for them.
    let host = site.site_host(&mias);
    let r = site
        .public(
            &owner,
            reqwest::Method::GET,
            &format!("/site-signin?host={host}&next=%2F&state={STATE}"),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 302);
    assert_eq!(r.headers()[LOCATION], format!("/a/{mias}"));
    let r = site
        .public(&owner, reqwest::Method::GET, &format!("/a/{mias}"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 404);
    // And the site itself serves the owner nothing.
    assert_eq!(site.on_site(&mias, "/", None).await.status(), 401);
}

#[tokio::test]
async fn a_page_shared_with_the_owner_opens_on_its_site_at_the_shares_level_alone() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let owner_pid = site.pid(&owner).await;
    let (mia, _) = site.member(&owner, "Mia").await;
    let mias = site.made_by(&mia, "Mia's plan").await;
    let shares = format!("/api/hosted/artifacts/{mias}/shares");
    let (s, v) = site
        .send(
            &mia,
            reqwest::Method::PUT,
            &shares,
            json!({"person": owner_pid, "access": "viewer"}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let share = v["share"]["id"].as_str().unwrap().to_string();
    let cookie = site.site_cookie(&owner, &mias).await;
    assert_eq!(site.on_site(&mias, "/", Some(&cookie)).await.status(), 200);
    // The owner reads as a viewer of Mia's page, never as its admin.
    let (s, v) = site
        .site_api(&mias, &cookie, reqwest::Method::GET, "whoami", None)
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["kind"], "owner", "{v}");
    assert_ne!(v["level"], "admin", "{v}");
    assert_eq!(v["can_edit"], false, "{v}");
    // A viewer uploads nothing to it.
    let form = reqwest::multipart::Form::new().part(
        "file",
        reqwest::multipart::Part::bytes(clax_testkit::FAKE_PNG.to_vec())
            .file_name("a.png")
            .mime_str("image/png")
            .unwrap(),
    );
    let r = site
        .raw
        .post(format!("{}/_clax/api/assets", site.ts.base))
        .header(HOST, site.site_host(&mias))
        .header(ORIGIN, format!("http://{}", site.site_host(&mias)))
        .header(COOKIE, &cookie)
        .multipart(form)
        .send()
        .await
        .unwrap();
    let status = r.status().as_u16();
    assert!(
        status == 403 || status == 404,
        "upload: {status} {}",
        r.text().await.unwrap()
    );
    let (_, assets) = site
        .send(
            &mia,
            reqwest::Method::GET,
            &format!("/api/artifacts/{mias}/assets"),
            Value::Null,
        )
        .await;
    assert_eq!(assets["assets"], json!([]), "{assets}");
    // Once Mia ends the share, the owner's next request is refused.
    let (s, _) = site
        .send(
            &mia,
            reqwest::Method::DELETE,
            &format!("{shares}/{share}"),
            Value::Null,
        )
        .await;
    assert!(s == 200 || s == 204, "{s}");
    assert_eq!(site.on_site(&mias, "/", Some(&cookie)).await.status(), 401);
}

#[tokio::test]
async fn only_its_maker_opens_a_persons_site_to_the_world_and_revoking_them_takes_it_down() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let owner_pid = site.pid(&owner).await;
    let (mia, mia_pid) = site.member(&owner, "Mia").await;
    let mias = site.made_by(&mia, "Mia's plan").await;
    // Out of the owner's reach, it is not there for them to open.
    let (s, v) = site.site_access(&owner, &mias, "world").await;
    assert_eq!(s, 404, "{v}");
    // Shared with the owner to edit, it is still Mia's to manage.
    let (s, v) = site
        .send(
            &mia,
            reqwest::Method::PUT,
            &format!("/api/hosted/artifacts/{mias}/shares"),
            json!({"person": owner_pid, "access": "editor"}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let (s, v) = site.site_access(&owner, &mias, "world").await;
    assert_eq!((s, code_of(&v)), (403, "admin_only"), "{v}");
    assert_eq!(site.on_site(&mias, "/", None).await.status(), 401);
    // Mia opens it, and anyone reads it: her choice, no leak.
    let (s, v) = site.site_access(&mia, &mias, "world").await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(site.on_site(&mias, "/", None).await.status(), 200);
    // Revoking Mia takes her pages down, her world site too, until she is
    // reinstated.
    let (s, v) = site
        .send(
            &owner,
            reqwest::Method::DELETE,
            &format!("/api/people/{mia_pid}"),
            Value::Null,
        )
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(site.on_site(&mias, "/", None).await.status(), 401);
    let (s, v) = site
        .send(
            &owner,
            reqwest::Method::POST,
            &format!("/api/people/{mia_pid}/reinstate"),
            json!({}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(site.on_site(&mias, "/", None).await.status(), 200);
}

#[tokio::test]
async fn only_its_maker_serves_a_persons_site_unrestricted() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let owner_pid = site.pid(&owner).await;
    let (mia, _) = site.member(&owner, "Mia").await;
    let mias = site.made_by(&mia, "Mia's plan").await;
    // Shared with the owner to edit, it is still Mia's to manage.
    let (s, v) = site
        .send(
            &mia,
            reqwest::Method::PUT,
            &format!("/api/hosted/artifacts/{mias}/shares"),
            json!({"person": owner_pid, "access": "editor"}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    for v in ["unrestricted", "self"] {
        let (s, body) = site.content_security_policy(&owner, &mias, v).await;
        assert_eq!((s, code_of(&body)), (403, "admin_only"), "{v}: {body}");
    }
    let aid = clax_core::ArtifactId::parse(&mias).unwrap();
    assert_eq!(
        site.ts.store.content_security_policy(&aid).unwrap(),
        clax_store::site_sessions::ContentSecurityPolicy::SelfOnly
    );
    // Mia, its maker, serves it unrestricted, from her browser, and returns
    // it to `self`.
    let (s, v) = site
        .content_security_policy(&mia, &mias, "unrestricted")
        .await;
    assert_eq!(
        (s, &v["artifact"]["content_security_policy"]),
        (200, &json!("unrestricted")),
        "{v}"
    );
    let (s, v) = site.content_security_policy(&owner, &mias, "self").await;
    assert_eq!((s, code_of(&v)), (403, "admin_only"), "{v}");
    let (s, v) = site.content_security_policy(&mia, &mias, "self").await;
    assert_eq!(
        (s, &v["artifact"]["content_security_policy"]),
        (200, &json!("self")),
        "{v}"
    );
}

#[tokio::test]
async fn revoking_a_person_closes_their_world_sites_visitor_sockets() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let (mia, mia_pid) = site.member(&owner, "Mia").await;
    let board = site.room_artifact("Board").await;
    let (mias, _) = site
        .ts
        .store
        .fork_artifact_async(
            &clax_core::audit::AuditCtx::DAEMON,
            &clax_core::ArtifactId::parse(&board).unwrap(),
            None,
            Some(&mia_pid),
            None,
        )
        .await
        .unwrap();
    let mias = mias.id;
    let (s, v) = site.site_access(&mia, &mias, "world").await;
    assert_eq!(s, 200, "{v}");
    let mut visitor = site.visitor_room(&mias).await;
    let welcome = visitor.next().await.unwrap().unwrap();
    assert!(welcome.to_text().unwrap().contains("welcome"), "{welcome}");
    let (s, v) = site
        .send(
            &owner,
            reqwest::Method::DELETE,
            &format!("/api/people/{mia_pid}"),
            Value::Null,
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let (code, reason) = closed(&mut visitor).await;
    assert_eq!((code, reason.as_str()), REVOKED);
}

#[tokio::test]
async fn a_cookieless_frame_on_a_hosted_link_shared_site_loads_directly_until_link_is_turned_off() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.artifact("Public plan").await;
    let link = format!("/api/hosted/artifacts/{aid}/link");
    let (s, v) = site
        .send(
            &owner,
            reqwest::Method::PUT,
            &link,
            json!({"access": "viewer"}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let host = site.site_host(&aid);
    let site_origin = format!("http://{host}");

    // Framed /_clax/session without cookies redirects straight to `next`,
    // setting no cookie and spending the presented code.
    let (s, src) = site
        .code(
            &Browser::default(),
            &aid,
            json!({"next": "/_clax/v/1/", "partitioned": true}),
        )
        .await;
    assert_eq!(s, 200);
    let path = &src[src.find("/_clax/session").unwrap()..];
    let r = site
        .raw
        .get(format!("{}{path}", site.ts.base))
        .header(HOST, &host)
        .header("sec-fetch-mode", "navigate")
        .header("sec-fetch-dest", "iframe")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 302);
    assert_eq!(r.headers()[LOCATION], "/_clax/v/1/");
    assert_eq!(r.headers()["cache-control"], "no-store");
    assert!(r.headers().get(SET_COOKIE).is_none());
    // Replaying that spent code even with the right state cookie mints nothing.
    let replay = site.redeem(&aid, &src).await;
    assert!(!sets_session(&replay), "the code was spent");

    // Framed navigation to the page without cookies renders 200 with private
    // caching, CORP same-origin, no ACAO and frame-ancestors CSP.
    let r = site
        .raw
        .get(format!("{}/_clax/v/1/", site.ts.base))
        .header(HOST, &host)
        .header("sec-fetch-mode", "navigate")
        .header("sec-fetch-dest", "iframe")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["cache-control"], "private, no-cache");
    assert_eq!(r.headers()["cross-origin-resource-policy"], "same-origin");
    assert!(r.headers().get("access-control-allow-origin").is_none());
    let csp = r.headers()["content-security-policy"].to_str().unwrap();
    assert!(csp.starts_with("frame-ancestors 'self'"), "{csp}");
    assert!(r.text().await.unwrap().contains("Public plan"));

    // Current index in a cookieless frame is `private, no-cache`.
    let r = site
        .raw
        .get(format!("{}/", site.ts.base))
        .header(HOST, &host)
        .header("sec-fetch-mode", "navigate")
        .header("sec-fetch-dest", "iframe")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["cache-control"], "private, no-cache");

    // Subresources, browser fetch() of HTML partials, whoami and artifact
    // all answer 200 without cookies.
    let css = site
        .raw
        .get(format!("{}/_clax/v/1/a.css", site.ts.base))
        .header(HOST, &host)
        .header("sec-fetch-mode", "no-cors")
        .header("sec-fetch-dest", "style")
        .send()
        .await
        .unwrap();
    assert_eq!(css.status(), 200);
    assert_eq!(
        css.headers()["cache-control"],
        "private, max-age=31536000, immutable"
    );
    assert_eq!(css.headers()["cross-origin-resource-policy"], "same-origin");

    let partial = site
        .raw
        .get(format!("{}/_clax/v/1/", site.ts.base))
        .header(HOST, &host)
        .header("sec-fetch-mode", "cors")
        .header("sec-fetch-dest", "empty")
        .header(ACCEPT, "text/html")
        .send()
        .await
        .unwrap();
    assert_eq!(partial.status(), 200);

    let whoami = site
        .raw
        .get(format!("{}/_clax/api/whoami", site.ts.base))
        .header(HOST, &host)
        .header("sec-fetch-mode", "cors")
        .header("sec-fetch-dest", "empty")
        .header("sec-fetch-site", "same-origin")
        .send()
        .await
        .unwrap();
    assert_eq!(whoami.status(), 200);
    assert_eq!(whoami.headers()["cache-control"], "no-store");
    let me: Value = whoami.json().await.unwrap();
    assert_eq!(
        me,
        json!({"kind": "link", "level": "public", "can_edit": false}),
        "{me}"
    );

    let art = site
        .raw
        .get(format!("{}/_clax/api/artifact", site.ts.base))
        .header(HOST, &host)
        .header("sec-fetch-site", "same-origin")
        .send()
        .await
        .unwrap();
    assert_eq!(art.status(), 200);

    // Cross-origin API reads remain blocked by origin_ok (403 forbidden_origin).
    let cross_site = site
        .raw
        .get(format!("{}/_clax/api/whoami", site.ts.base))
        .header(HOST, &host)
        .header("sec-fetch-site", "cross-site")
        .send()
        .await
        .unwrap();
    assert_eq!(cross_site.status(), 403);
    assert_eq!(
        code_of(&cross_site.json().await.unwrap()),
        "forbidden_origin"
    );
    let foreign_origin = site
        .raw
        .get(format!("{}/_clax/api/whoami", site.ts.base))
        .header(HOST, &host)
        .header(ORIGIN, "https://evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(foreign_origin.status(), 403);
    assert_eq!(
        code_of(&foreign_origin.json().await.unwrap()),
        "forbidden_origin"
    );

    // Top-level navigations (browser document or curl Accept: text/html)
    // still redirect to /site-signin so signed-in members get their first-party
    // session.
    for (mode, dest) in [(Some("navigate"), Some("document")), (None, None)] {
        let mut req = site
            .raw
            .get(format!("{}/", site.ts.base))
            .header(HOST, &host)
            .header(ACCEPT, "text/html");
        if let Some(m) = mode {
            req = req.header("sec-fetch-mode", m);
        }
        if let Some(d) = dest {
            req = req.header("sec-fetch-dest", d);
        }
        let r = req.send().await.unwrap();
        assert_eq!(r.status(), 302, "{mode:?} {dest:?}");
        assert!(
            r.headers()[LOCATION]
                .to_str()
                .unwrap()
                .starts_with(&format!("{}/site-signin?", site.origin)),
            "{:?}",
            r.headers()[LOCATION]
        );
    }

    // A stale or expired site cookie is never silently downgraded to anonymous
    // Link: framed navigation goes to /site-signin, subresource answers 401.
    let stale_nav = site
        .raw
        .get(format!("{}/_clax/v/1/", site.ts.base))
        .header(HOST, &host)
        .header("sec-fetch-mode", "navigate")
        .header("sec-fetch-dest", "iframe")
        .header(COOKIE, "clax_site=expired-or-revoked")
        .send()
        .await
        .unwrap();
    assert_eq!(stale_nav.status(), 302);
    assert!(
        stale_nav.headers()[LOCATION]
            .to_str()
            .unwrap()
            .contains("/site-signin?")
    );
    let stale_sub = site
        .raw
        .get(format!("{}/_clax/v/1/a.css", site.ts.base))
        .header(HOST, &host)
        .header(COOKIE, "clax_site=expired-or-revoked")
        .send()
        .await
        .unwrap();
    assert_eq!(stale_sub.status(), 401);

    // Turning the link off immediately cuts off cookieless requests.
    let (s, _) = site
        .send(&owner, reqwest::Method::PUT, &link, json!({"access": null}))
        .await;
    assert_eq!(s, 200);
    for path in [
        "/_clax/session?code=nope&next=%2F_clax%2Fv%2F1%2F",
        "/_clax/v/1/",
    ] {
        let r = site
            .raw
            .get(format!("{}{path}", site.ts.base))
            .header(HOST, &host)
            .header("sec-fetch-mode", "navigate")
            .header("sec-fetch-dest", "iframe")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200, "{path}");
        assert_eq!(r.headers()["cache-control"], "no-store", "{path}");
        let html = r.text().await.unwrap();
        assert!(html.contains("clax:no-cookie"), "{path}: {html}");
        assert!(!html.contains("Public plan"), "{path}: {html}");
    }
    for path in ["/_clax/v/1/a.css", "/_clax/api/whoami"] {
        let r = site
            .raw
            .get(format!("{}{path}", site.ts.base))
            .header(HOST, &host)
            .header(ORIGIN, &site_origin)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 401, "{path}");
    }

    // Revoking the maker of a link-shared artifact immediately cuts off
    // cookieless frames until they are reinstated.
    let (mia, mia_pid) = site.member(&owner, "Mia").await;
    let mias = site.made_by(&mia, "Mia's link page").await;
    let (s, v) = site
        .send(
            &mia,
            reqwest::Method::PUT,
            &format!("/api/hosted/artifacts/{mias}/link"),
            json!({"access": "viewer"}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let mia_host = site.site_host(&mias);
    let framed_mia = || {
        site.raw
            .get(format!("{}/_clax/v/1/", site.ts.base))
            .header(HOST, &mia_host)
            .header("sec-fetch-mode", "navigate")
            .header("sec-fetch-dest", "iframe")
            .send()
    };
    let ok = framed_mia().await.unwrap();
    assert_eq!(ok.status(), 200);
    assert!(!ok.text().await.unwrap().contains("clax:no-cookie"));
    let (s, v) = site
        .send(
            &owner,
            reqwest::Method::DELETE,
            &format!("/api/people/{mia_pid}"),
            Value::Null,
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let revoked = framed_mia().await.unwrap();
    assert_eq!(revoked.status(), 200);
    assert!(revoked.text().await.unwrap().contains("clax:no-cookie"));
    let (s, v) = site
        .send(
            &owner,
            reqwest::Method::POST,
            &format!("/api/people/{mia_pid}/reinstate"),
            json!({}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let back = framed_mia().await.unwrap();
    assert_eq!(back.status(), 200);
    assert!(!back.text().await.unwrap().contains("clax:no-cookie"));
}

#[tokio::test]
async fn a_cookieless_frame_on_a_world_site_redirects_to_next_from_session() {
    // Hosted daemon: world site with no link_access.
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.artifact("World doc").await;
    let (s, v) = site.site_access(&owner, &aid, "world").await;
    assert_eq!(s, 200, "{v}");
    let host = site.site_host(&aid);
    let r = site
        .raw
        .get(format!(
            "{}/_clax/session?code=nope&next=%2F_clax%2Fv%2F1%2F",
            site.ts.base
        ))
        .header(HOST, &host)
        .header("sec-fetch-mode", "navigate")
        .header("sec-fetch-dest", "iframe")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 302);
    assert_eq!(r.headers()[LOCATION], "/_clax/v/1/");
    assert_eq!(r.headers()["cache-control"], "no-store");
    assert!(r.headers().get(SET_COOKIE).is_none());
    let page = site
        .raw
        .get(format!("{}/_clax/v/1/", site.ts.base))
        .header(HOST, &host)
        .header("sec-fetch-mode", "navigate")
        .header("sec-fetch-dest", "iframe")
        .send()
        .await
        .unwrap();
    assert_eq!(page.status(), 200);
    assert!(page.text().await.unwrap().contains("World doc"));
    let me: Value = site
        .visitor_api(&aid, reqwest::Method::GET, "whoami", None)
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(me["kind"], "visitor", "{me}");
    // Closing back to private returns no_cookie_page from /_clax/session.
    let (s, v) = site.site_access(&owner, &aid, "private").await;
    assert_eq!(s, 200, "{v}");
    let closed = site
        .raw
        .get(format!(
            "{}/_clax/session?code=nope&next=%2F_clax%2Fv%2F1%2F",
            site.ts.base
        ))
        .header(HOST, &host)
        .header("sec-fetch-mode", "navigate")
        .header("sec-fetch-dest", "iframe")
        .send()
        .await
        .unwrap();
    assert_eq!(closed.status(), 200);
    assert!(closed.text().await.unwrap().contains("clax:no-cookie"));

    // Local daemon: world site also redirects cookieless frames straight to next.
    let local = TestServer::spawn().await;
    let laid = local
        .publish("Local world", &[("index.html", "<p>hello local world")])
        .await["artifact"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let patch = local
        .authed(
            local
                .client
                .patch(format!("{}/api/artifacts/{laid}", local.base)),
        )
        .json(&json!({"site_access": "world"}))
        .send()
        .await
        .unwrap();
    assert_eq!(patch.status(), 200);
    let raw = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let r = raw
        .get(format!(
            "{}/_clax/session?code=nope&next=%2F_clax%2Fv%2F1%2F",
            local.base
        ))
        .header(HOST, local.site_host(&laid))
        .header("sec-fetch-mode", "navigate")
        .header("sec-fetch-dest", "iframe")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 302);
    assert_eq!(r.headers()[LOCATION], "/_clax/v/1/");
    assert_eq!(r.headers()["cache-control"], "no-store");
    assert!(r.headers().get(SET_COOKIE).is_none());
}

#[tokio::test]
async fn a_cookieless_link_room_socket_closes_when_link_turns_off_and_reopens_while_link_is_on() {
    use clax_http::identity::SocketCredentials;
    use clax_http::site_access::SiteCredentials;
    use clax_server::routes::room::{self, RoomStep};
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.room_artifact("Public board").await;
    let link = format!("/api/hosted/artifacts/{aid}/link");
    let set = |access: Value| {
        site.send(
            &owner,
            reqwest::Method::PUT,
            &link,
            json!({"access": access}),
        )
    };
    let (s, v) = set(json!("viewer")).await;
    assert_eq!(s, 200, "{v}");

    // Open a room WebSocket on the site host without any cookie.
    let mut req = format!(
        "{}/_clax/api/room?peer=000000000000000c",
        site.ts.base.replacen("http://", "ws://", 1)
    )
    .into_client_request()
    .unwrap();
    let h = req.headers_mut();
    h.insert("host", site.site_host(&aid).parse().unwrap());
    h.insert(
        "origin",
        format!("http://{}", site.site_host(&aid)).parse().unwrap(),
    );
    let mut live = tokio_tungstenite::connect_async(req)
        .await
        .expect("cookieless link upgrade")
        .0;
    let welcome = live.next().await.unwrap().unwrap();
    assert!(welcome.to_text().unwrap().contains("welcome"), "{welcome}");

    // Durable Object reopen path with SiteCredentials::Link succeeds while
    // the link is on, and a non-hosted check refuses it.
    let s_state = &site.ts.state;
    let none = SocketCredentials::default();
    let Some(Ok((mut reopened, first))) = room::reopen(
        s_state,
        &aid,
        "000000000000000r",
        &[],
        &none,
        Some(&SiteCredentials::Link),
    )
    .await
    else {
        panic!("cookieless link socket reopens while link is on");
    };
    assert!(first[0].contains("welcome"), "{first:?}");
    assert_eq!(reopened.site(), Some(&SiteCredentials::Link));
    let parsed = clax_core::ArtifactId::parse(&aid).unwrap();
    assert_eq!(
        SiteCredentials::Link
            .check(&site.ts.store, false, &parsed)
            .unwrap(),
        None,
        "a local daemon never admits cookieless link credentials"
    );

    // Changing link access to commenter keeps the socket open.
    assert_eq!(set(json!("commenter")).await.0, 200);
    stays_open(&mut live).await;

    // Turning link access off closes the live socket 4403 revoked, fails the
    // reopened socket's recheck, and prevents reopening after a wake.
    assert_eq!(set(Value::Null).await.0, 200);
    let (code, reason) = closed(&mut live).await;
    assert_eq!((code, reason.as_str()), REVOKED);
    let check = reopened
        .drain()
        .into_iter()
        .find_map(|step| match step {
            RoomStep::Recheck(c) => Some(c),
            _ => None,
        })
        .expect("cookieless link socket asks to be rechecked on Event::Access");
    assert!(!check.stays(s_state).await, "link is off");
    assert!(
        room::reopen(
            s_state,
            &aid,
            "000000000000000r",
            &[],
            &none,
            Some(&SiteCredentials::Link),
        )
        .await
        .is_none(),
        "after link turns off, reopen refuses SiteCredentials::Link"
    );
}
