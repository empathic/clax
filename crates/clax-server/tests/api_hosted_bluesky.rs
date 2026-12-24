//! Bluesky sign-in on a hosted daemon (`clax_server::connections` with
//! `clax_http::connections::bluesky`), end to end against a fake AT
//! Protocol network on a loopback port (`clax_testkit::atproto`): the
//! daemon's public origin is `http://localhost:<port>`, so it signs in as
//! atproto's loopback client, whose callback is on `127.0.0.1`, and ends
//! signed in on `localhost`, where the browser may write; a new account is
//! a member at once; a start another site's page began starts nothing; a
//! callback naming another issuer is refused before any code exchange; and
//! a client's starts draw on its sign-in budget.

use crate::common::hop_target;
use clax_core::working::ManualClock;
use clax_testkit::TestServer;
use clax_testkit::atproto::FakeAtproto;
use reqwest::header::{COOKIE, HOST, LOCATION, ORIGIN, SET_COOKIE};
use serde_json::{Value, json};
use std::sync::Arc;

const ALICE: &str = "did:plc:ewvi7nxzyoun6zhxrhs64oiz";

struct Site {
    ts: TestServer,
    clock: Arc<ManualClock>,
    fake: FakeAtproto,
    http: reqwest::Client,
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

fn location(res: &reqwest::Response) -> String {
    res.headers()[LOCATION].to_str().unwrap().to_string()
}

impl Site {
    /// A site on `http://localhost:<port>` offering Bluesky through the
    /// fake network.
    async fn new() -> Site {
        let fake = FakeAtproto::start().await;
        fake.account(ALICE, "alice.test", Some("Alice"));
        let clock = Arc::new(ManualClock::at("2026-12-10T10:00:00Z"));
        let limits: Arc<dyn clax_core::working::Clock> = clock.clone();
        let bluesky = fake.bluesky();
        let ts = TestServer::spawn_hosted_with(clock.clone(), Some("the setup secret"), move |s| {
            let origin = format!("http://localhost:{}", s.port);
            let h = clax_http::hosted::Hosted::new(&origin, Some("the setup secret"))
                .unwrap()
                .with_clock(limits)
                .with_connection(Arc::new(bluesky));
            s.hosted = Some(Arc::new(h));
        })
        .await;
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        Site {
            ts,
            clock,
            fake,
            http,
        }
    }

    fn port(&self) -> u16 {
        self.ts.addr.port()
    }

    /// The public host, `localhost:<port>`.
    fn host(&self) -> String {
        format!("localhost:{}", self.port())
    }

    /// The host the provider returns the browser to, `127.0.0.1:<port>`.
    fn loopback(&self) -> String {
        format!("127.0.0.1:{}", self.port())
    }

    /// `GET path` as the browser sends it to `host`, from a page that
    /// relates to it as `from` (`Sec-Fetch-Site`) says.
    async fn get_from(
        &self,
        host: &str,
        path: &str,
        cookie: Option<&str>,
        from: Option<&str>,
    ) -> reqwest::Response {
        let mut r = self
            .http
            .get(format!("{}{path}", self.ts.base))
            .header(HOST, host);
        if let Some(c) = cookie {
            r = r.header(COOKIE, c);
        }
        if let Some(f) = from {
            r = r.header("sec-fetch-site", f);
        }
        r.send().await.unwrap()
    }

    /// [`Site::get_from`] at the public host, from the daemon's own page.
    async fn get(&self, path: &str, cookie: Option<&str>) -> reqwest::Response {
        self.get_from(&self.host(), path, cookie, Some("same-origin"))
            .await
    }

    /// Starts a sign-in for `hint` from the sign-in page and follows it to
    /// the callback the fake authorization server sends the browser to:
    /// the callback's path and query, and the flow cookie, which the
    /// public host holds.
    async fn authorized(&self, hint: &str) -> (String, String) {
        self.clock.advance(60);
        let start = format!("/auth/bluesky?hint={hint}&next=%2Fgallery");
        let res = self.get(&start, None).await;
        assert_eq!(res.status(), 303, "{}", res.text().await.unwrap());
        let flow = cookie_of(&res, "clax_flow_bluesky").expect("a flow cookie");
        let authorize = url::Url::parse(&location(&res)).unwrap();
        assert_eq!(
            authorize.as_str().split('?').next().unwrap(),
            format!("{}/oauth/authorize", self.fake.base)
        );
        let client_id = authorize
            .query_pairs()
            .find(|(k, _)| k == "client_id")
            .unwrap()
            .1
            .to_string();
        assert!(client_id.starts_with("http://localhost?"), "{client_id}");
        let res = self.http.get(authorize).send().await.unwrap();
        assert_eq!(res.status(), 303);
        let back = url::Url::parse(&location(&res)).unwrap();
        assert_eq!(
            (back.host_str(), back.port(), back.path()),
            (
                Some("127.0.0.1"),
                Some(self.port()),
                "/auth/bluesky/callback"
            )
        );
        (
            format!("{}?{}", back.path(), back.query().unwrap()),
            format!("clax_flow_bluesky={flow}"),
        )
    }

    /// The callback as the browser follows it from the provider: at
    /// `127.0.0.1`, which holds no cookie and sends it on to the public
    /// host, whose answer this is.
    async fn returned(&self, callback: &str, flow: &str) -> reqwest::Response {
        let from = Some("cross-site");
        let res = self.get_from(&self.loopback(), callback, None, from).await;
        assert_eq!(res.status(), 303, "{}", res.text().await.unwrap());
        assert!(!res.headers().contains_key(SET_COOKIE));
        let to = location(&res);
        assert_eq!(to, format!("http://{}{callback}", self.host()));
        self.get_from(&self.host(), callback, Some(flow), from)
            .await
    }

    /// Signs a new browser in as the account `hint` names: the session
    /// cookie, on the public host.
    async fn sign_in(&self, hint: &str) -> String {
        let (callback, flow) = self.authorized(hint).await;
        let res = self.returned(&callback, &flow).await;
        assert_eq!(res.status(), 200);
        let session = cookie_of(&res, "clax_session").expect("a session");
        assert_eq!(hop_target(res).await, "/gallery");
        format!("clax_session={session}")
    }

    async fn me(&self, session: &str) -> Value {
        self.get("/api/hosted/me", Some(session))
            .await
            .json()
            .await
            .unwrap()
    }
}

#[tokio::test]
async fn a_bluesky_handle_signs_in_and_a_new_account_is_a_member() {
    let site = Site::new().await;
    // The sign-in page offers Bluesky, asking for a handle.
    let me = site
        .get("/api/hosted/me", None)
        .await
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(
        me["connections"],
        json!([{"id": "bluesky", "protocol": "atproto", "label": "Bluesky", "needs_handle": true}]),
        "{me}"
    );
    let alice = site.sign_in("@Alice.test").await;
    let me = site.me(&alice).await;
    assert_eq!(
        (&me["signed_in"], &me["person"]["owner"]),
        (&json!(true), &json!(false)),
        "{me}"
    );
    let pid = me["person"]["public_id"].as_str().unwrap();
    assert!(
        site.ts.store.person_rights(pid).is_ok(),
        "a member at once: {me}"
    );
    assert!(site.ts.store.identity_known("bluesky", ALICE).unwrap());
    // Signing in again finds the same account.
    let again = site.sign_in(ALICE).await;
    assert_eq!(
        site.me(&again).await["person"]["public_id"],
        me["person"]["public_id"]
    );
}

/// The browser ends on the public origin, so its writes pass the gate:
/// signing out, here.
#[tokio::test]
async fn a_browser_signed_in_through_the_loopback_client_may_write() {
    let site = Site::new().await;
    let alice = site.sign_in("alice.test").await;
    let res = site
        .http
        .post(format!("{}/api/hosted/signout", site.ts.base))
        .header(HOST, site.host())
        .header(ORIGIN, format!("http://{}", site.host()))
        .header(COOKIE, &alice)
        .send()
        .await
        .unwrap();
    assert!(
        res.status().is_success(),
        "{} {}",
        res.status(),
        res.text().await.unwrap()
    );
    assert_eq!(site.me(&alice).await["signed_in"], false);
}

/// A start that another site's page began names the page's choice of
/// account, not the person's: it starts nothing, resolves nothing, and
/// goes to the sign-in page. One from the daemon's own page, or from the
/// person, starts.
#[tokio::test]
async fn a_start_from_another_site_goes_to_the_sign_in_page_and_starts_nothing() {
    let site = Site::new().await;
    let host = site.host();
    // More than the sign-in budget holds, of a handle no one has: a start
    // that resolved it would be refused, first for the handle.
    for n in 0..12 {
        let from = ["cross-site", "same-site"][n % 2];
        for (path, to) in [
            (
                "/auth/bluesky?hint=nobody.test&next=%2Fdevice%3Fcode%3DX",
                "/signin?next=%2Fdevice%3Fcode%3DX",
            ),
            ("/auth/bluesky?hint=did:plc:mallory", "/signin"),
            ("/auth/bluesky", "/signin"),
        ] {
            let res = site.get_from(&host, path, None, Some(from)).await;
            assert_eq!(res.status(), 303, "{from} {path}");
            assert_eq!(location(&res), to, "{from} {path}");
            assert!(!res.headers().contains_key(SET_COOKIE), "{from} {path}");
        }
    }
    for from in [Some("same-origin"), Some("none"), None] {
        let res = site
            .get_from(&host, "/auth/bluesky?hint=alice.test", None, from)
            .await;
        assert_eq!(res.status(), 303, "{from:?}");
        assert!(
            location(&res).starts_with(&site.fake.base),
            "{from:?}: {}",
            location(&res)
        );
        assert!(cookie_of(&res, "clax_flow_bluesky").is_some(), "{from:?}");
    }
}

/// A start on `127.0.0.1`, whoever began it, starts nothing there: it goes
/// to the public origin's sign-in page.
#[tokio::test]
async fn a_start_off_the_public_origin_goes_to_its_sign_in_page() {
    let site = Site::new().await;
    for from in [Some("cross-site"), Some("same-origin"), Some("none"), None] {
        let res = site
            .get_from(
                &site.loopback(),
                "/auth/bluesky?hint=alice.test&next=%2Fgallery",
                None,
                from,
            )
            .await;
        assert_eq!(res.status(), 303, "{from:?}");
        assert_eq!(
            location(&res),
            format!("http://{}/signin?next=%2Fgallery", site.host()),
            "{from:?}"
        );
        assert!(!res.headers().contains_key(SET_COOKIE), "{from:?}");
    }
}

#[tokio::test]
async fn a_callback_from_another_issuer_is_refused() {
    let site = Site::new().await;
    let (callback, flow) = site.authorized("alice.test").await;
    let mut url = url::Url::parse(&format!("http://x{callback}")).unwrap();
    let pairs: Vec<(String, String)> = url
        .query_pairs()
        .map(|(k, v)| {
            let v = if k == "iss" {
                "https://evil.example.com".to_string()
            } else {
                v.into_owned()
            };
            (k.into_owned(), v)
        })
        .collect();
    url.query_pairs_mut().clear().extend_pairs(pairs);
    let res = site
        .returned(&format!("{}?{}", url.path(), url.query().unwrap()), &flow)
        .await;
    assert_eq!(res.status(), 400);
    assert!(cookie_of(&res, "clax_session").is_none());
    let page = res.text().await.unwrap();
    assert!(page.contains("Sign-in failed"), "{page}");
    assert!(!site.ts.store.identity_known("bluesky", ALICE).unwrap());
    // Refused at the issuer check: the code was never exchanged.
    assert_eq!(site.fake.token_requests(), 0);
    // The same callback with its own issuer is exchanged, and signs in.
    let res = site.returned(&callback, &flow).await;
    assert_eq!(res.status(), 200);
    assert!(cookie_of(&res, "clax_session").is_some());
    assert_eq!(site.fake.token_requests(), 1);
}

/// A failed Bluesky start offers to sign in again from the sign-in page,
/// where the handle is typed, returning to where the flow was going.
#[tokio::test]
async fn a_failed_start_tries_again_from_the_sign_in_page_toward_next() {
    let site = Site::new().await;
    let res = site
        .get(
            "/auth/bluesky?hint=nobody.test&next=%2Fdevice%3Fcode%3DX",
            None,
        )
        .await;
    assert_eq!(res.status(), 400);
    let page = res.text().await.unwrap();
    assert!(page.contains("No Bluesky account answers"), "{page}");
    assert!(
        page.contains(
            "<a href=\"/signin?next=%2Fdevice%3Fcode%3DX\">Sign in again with Bluesky</a>"
        ),
        "{page}"
    );
    assert!(
        page.contains("<a href=\"/signin?next=%2Fdevice%3Fcode%3DX\">Other ways to sign in</a>"),
        "{page}"
    );
}

#[tokio::test]
async fn a_clients_starts_draw_on_its_sign_in_budget() {
    let site = Site::new().await;
    // Ten starts in a burst resolve the handle; the next is refused before
    // it fetches anything.
    for n in 0..10 {
        let res = site.get("/auth/bluesky?hint=alice.test", None).await;
        assert_eq!(res.status(), 303, "start {n}");
    }
    let res = site.get("/auth/bluesky?hint=alice.test", None).await;
    assert_eq!(res.status(), 429);
    assert!(cookie_of(&res, "clax_flow_bluesky").is_none());
    let page = res.text().await.unwrap();
    assert!(page.contains("Too many sign-ins"), "{page}");
    // The budget comes back with time.
    site.clock.advance(60);
    let res = site.get("/auth/bluesky?hint=alice.test", None).await;
    assert_eq!(res.status(), 303);
}

#[tokio::test]
async fn the_client_metadata_is_served_only_on_an_https_origin_offering_bluesky() {
    // A loopback origin's client has no document.
    let site = Site::new().await;
    let res = site.get("/oauth/client-metadata.json", None).await;
    assert_eq!(res.status(), 404);

    // An https origin offering Bluesky serves it: only what AT Protocol
    // OAuth requires, nothing about the instance.
    let clock = Arc::new(ManualClock::at("2026-12-10T10:00:00Z"));
    let ts = TestServer::spawn_hosted_with(clock.clone(), None, |s| {
        let h = clax_http::hosted::Hosted::new("https://clax.example", None)
            .unwrap()
            .with_name(Some("Studio Clax".into()))
            .with_legal(Some(clax_core::config::Legal::Bundled))
            .with_connection(Arc::new(clax_http::connections::bluesky::Bluesky::native()));
        s.hosted = Some(Arc::new(h));
    })
    .await;
    let res = ts
        .client
        .get(format!("{}/oauth/client-metadata.json", ts.base))
        .header(HOST, "clax.example")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()["content-type"], "application/json");
    assert!(
        res.headers()["cache-control"]
            .to_str()
            .unwrap()
            .contains("max-age=300")
    );
    let doc: Value = res.json().await.unwrap();
    assert_eq!(
        doc,
        json!({
            "client_id": "https://clax.example/oauth/client-metadata.json",
            "redirect_uris": ["https://clax.example/auth/bluesky/callback"],
            "scope": "atproto",
            "grant_types": ["authorization_code"],
            "response_types": ["code"],
            "token_endpoint_auth_method": "none",
            "dpop_bound_access_tokens": true,
        })
    );

    // Without Bluesky, nothing is there.
    let plain = TestServer::spawn_hosted(clock, None).await;
    let res = plain
        .client
        .get(format!("{}/oauth/client-metadata.json", plain.base))
        .header(HOST, format!("localhost:{}", plain.addr.port()))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 404);
}
