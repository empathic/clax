//! Who reads an artifact's site (`clax_http::site_access`): a pass from the
//! clax's shell object (`POST /api/artifacts/<id>/pass`, or the public
//! host's `/site-signin`), decided by the clax's app object on every
//! request (the access design of 2026-12-17).

use clax_core::working::ManualClock;
use clax_http::site_access::StateSecret;
use clax_testkit::TestServer;
use futures::StreamExt;
use reqwest::header::{ACCEPT, COOKIE, HOST, LOCATION, ORIGIN, SET_COOKIE};
use serde_json::{Value, json};
use std::sync::Arc;

const SECRET: &str = "the setup secret";

/// A hosted daemon on a stopped clock, whose sites are `<id>.localhost`.
struct Site {
    ts: TestServer,
    clock: Arc<ManualClock>,
    origin: String,
    /// Sends no redirect on.
    raw: reqwest::Client,
    /// The handshake state this file's browser holds on each site
    /// ([`Site::state`]).
    states: std::sync::Mutex<std::collections::HashMap<String, StateSecret>>,
}

/// A browser: its clax.dev session cookie, if any.
#[derive(Clone, Default)]
struct Browser {
    cookie: Option<String>,
}

impl Site {
    async fn new() -> Site {
        Site::new_with(|_| {}).await
    }

    /// [`Site::new`], `f` changing the daemon's state before it serves.
    async fn new_with(f: impl FnOnce(&mut clax_http::state::AppState)) -> Site {
        let clock = Arc::new(ManualClock::at("2026-10-22T10:00:00Z"));
        let ts = TestServer::spawn_hosted_with(clock.clone(), Some(SECRET), f).await;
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
            states: std::sync::Mutex::default(),
        }
    }

    /// The handshake state this file's browser holds on `aid`'s site, as
    /// the site issued it: the same until it expires.
    fn state(&self, aid: &str) -> StateSecret {
        let now = self.ts.state.apps.now();
        let mut states = self.states.lock().unwrap();
        let st = states
            .entry(aid.to_string())
            .or_insert_with(|| self.ts.site_state(aid));
        if st.expires <= now {
            *st = self.ts.site_state(aid);
        }
        st.clone()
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

    /// A code for `b`'s pass for `aid` (`POST /api/artifacts/<id>/pass`),
    /// as the address a tab's `/site-signin` sends it to: the site's
    /// `/_clax/session?code=&state=&next=`, bound to the hash of
    /// [`Site::state`] unless `body` names a state, going on to `body`'s `next` (`/`). The status,
    /// and that address ("" without a code).
    async fn code(&self, b: &Browser, aid: &str, body: Value) -> (u16, String) {
        let held = self.state(aid).hash();
        let state = body["state"].as_str().unwrap_or(&held);
        let (s, v) = self
            .send(
                b,
                reqwest::Method::POST,
                &format!("/api/artifacts/{aid}/pass"),
                json!({"state": state}),
            )
            .await;
        let Some(code) = v["code"].as_str() else {
            return (s, String::new());
        };
        assert!(v.get("pass").is_none(), "no pass leaves the instance: {v}");
        let next = body["next"].as_str().unwrap_or("/");
        let mut u =
            reqwest::Url::parse(&format!("http://{}/_clax/session", self.site_host(aid))).unwrap();
        u.query_pairs_mut()
            .append_pair("code", code)
            .append_pair("state", state)
            .append_pair("next", next);
        (s, u.to_string())
    }

    /// Follows `src` on `aid`'s site host with [`Site::state`]'s cookie:
    /// the response, unfollowed.
    async fn redeem(&self, aid: &str, src: &str) -> reqwest::Response {
        let held = self.state(aid).secret;
        self.redeem_as(aid, src, Some(&held)).await
    }

    /// [`Site::redeem`] by a browser whose state cookie holds `state`
    /// (none: no state cookie).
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
    // The handshake's state: its secret held by the browser, its hash
    // named in the address.
    let state = &to[prefix.len()..];
    let set = r.headers()[SET_COOKIE].to_str().unwrap();
    let secret = set
        .strip_prefix("clax_site_state=")
        .unwrap()
        .split(';')
        .next()
        .unwrap();
    assert_eq!(state, clax_http::site_access::state_hash(secret));
    assert!(
        set.starts_with(&format!(
            "clax_site_state={secret}; Path=/; Max-Age=600; HttpOnly"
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

/// The frame's pass, which the shell sends its frame to set beside its
/// state, is set partitioned; a tab's, from `/site-signin`'s hand-back,
/// `SameSite=Lax`.
#[tokio::test]
async fn the_frames_pass_is_set_partitioned_and_a_tabs_lax() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let st = site.state(&aid);
    let sh = st.hash();
    // The shell gets a code and sends its frame to the site with the code
    // and the state's hash.
    let framed = |cookie: Option<String>| {
        let (site, owner, aid, sh) = (&site, &owner, aid.clone(), sh.clone());
        async move {
            let (s, v) = site
                .send(
                    owner,
                    reqwest::Method::POST,
                    &format!("/api/artifacts/{aid}/pass"),
                    json!({"state": sh}),
                )
                .await;
            assert_eq!(s, 200, "{v}");
            let code = v["code"].as_str().unwrap();
            let mut r = site
                .raw
                .get(format!(
                    "{}/_clax/session?code={code}&state={sh}&next=%2F_clax%2Fv%2F1%2F",
                    site.ts.base
                ))
                .header(HOST, site.site_host(&aid))
                .header("sec-fetch-dest", "iframe");
            if let Some(c) = cookie {
                r = r.header(COOKIE, format!("clax_site_state={c}"));
            }
            r.send().await.unwrap()
        }
    };
    // Beside another state, or none, nothing is set.
    for held in [Some("another".to_string()), None] {
        let r = framed(held.clone()).await;
        assert!(!sets_session(&r), "{held:?}");
    }
    let r = framed(Some(st.secret.clone())).await;
    assert_eq!(r.status(), 302);
    assert_eq!(r.headers()[LOCATION], "/_clax/v/1/");
    // The frame keeps its state, as another tab's frame may be at its
    // handshake with it: only the pass is set.
    assert_eq!(r.headers().get_all(SET_COOKIE).iter().count(), 1);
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
    // A tab's hand-back is `SameSite=Lax`, unpartitioned, and goes on to
    // its page.
    let (_, src) = site
        .code(&owner, &aid, json!({"next": "/_clax/v/1/"}))
        .await;
    let r = site.redeem(&aid, &src).await;
    assert_eq!(r.status(), 302);
    assert_eq!(r.headers()[LOCATION], "/_clax/v/1/");
    assert_eq!(r.headers()["referrer-policy"], "no-referrer");
    let set = r.headers()[SET_COOKIE].to_str().unwrap();
    assert!(
        set.contains("SameSite=Lax") && !set.contains("Partitioned"),
        "{set}"
    );
    // No one gets no pass where the artifact is not shared by link.
    let (s, _) = site.code(&Browser::default(), &aid, json!({})).await;
    assert_eq!(s, 404, "the artifact is not shared by link");
}

/// A code the browser chose that no header may carry, that is not shaped
/// as one, or that is shaped as a pass, beside the right state, sets
/// nothing and keeps the site answering.
#[tokio::test]
async fn a_code_not_made_for_it_sets_no_cookie() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let st = site.state(&aid);
    let sh = st.hash();
    let pass_shaped = "A".repeat(220);
    for bad in [
        "%0A",
        "a%0D%0ASet-Cookie:%20x=1",
        "a%3Bb",
        "a.b",
        pass_shaped.as_str(),
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
    ] {
        let r = site
            .raw
            .get(format!(
                "{}/_clax/session?code={bad}&state={sh}&next=%2F",
                site.ts.base
            ))
            .header(HOST, site.site_host(&aid))
            .header(COOKIE, format!("clax_site_state={}", st.secret))
            .send()
            .await
            .unwrap();
        assert!(!r.status().is_server_error(), "{bad}");
        assert!(!sets_session(&r), "{bad}");
    }
    let cookie = site.site_cookie(&owner, &aid).await;
    assert_eq!(site.on_site(&aid, "/", Some(&cookie)).await.status(), 200);
}

/// A code sets its pass once: the second visit of its address sets
/// nothing. A code past its minute, or visited beside another state than
/// the one it was made for, sets nothing either; and no address a browser
/// is sent to holds the pass.
#[tokio::test]
async fn a_code_sets_its_pass_once_within_its_minute_beside_its_state() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let st = site.state(&aid);
    let sh = st.hash();
    let (_, src) = site.code(&owner, &aid, json!({})).await;
    let q: std::collections::HashMap<String, String> = reqwest::Url::parse(&src)
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect();
    let mut keys: Vec<&str> = q.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["code", "next", "state"], "{src}");
    assert!(clax_http::access_notices::code_shaped(&q["code"]), "{src}");
    assert!(sets_session(&site.redeem(&aid, &src).await));
    assert!(!sets_session(&site.redeem(&aid, &src).await), "spent");
    // Made for another browser's state: a visit beside this browser's
    // state sets nothing and spends the code, so the browser it was made
    // for gets nothing either.
    let another = site.ts.site_state(&aid);
    let ah = another.hash();
    let (_, other) = site.code(&owner, &aid, json!({"state": ah})).await;
    assert!(!sets_session(&site.redeem(&aid, &other).await));
    let held = other.replace(&format!("state={ah}"), &format!("state={sh}"));
    assert!(
        !sets_session(&site.redeem(&aid, &held).await),
        "bound to its state"
    );
    assert!(
        !sets_session(
            &site
                .redeem_as(&aid, &other, Some(another.secret.as_str()))
                .await
        ),
        "spent by the visit beside another state"
    );
    let (_, theirs) = site.code(&owner, &aid, json!({"state": ah})).await;
    assert!(sets_session(
        &site
            .redeem_as(&aid, &theirs, Some(another.secret.as_str()))
            .await
    ));
    // Past its minute.
    let (_, late) = site.code(&owner, &aid, json!({})).await;
    site.clock.advance(61);
    assert!(!sets_session(&site.redeem(&aid, &late).await), "expired");
    // A tab's `/site-signin` hands out the code alone too.
    let host = site.site_host(&aid);
    let r = site
        .public(
            &owner,
            reqwest::Method::GET,
            &format!("/site-signin?host={host}&next=%2F&state={sh}"),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 302);
    let to = r.headers()[LOCATION].to_str().unwrap().to_string();
    let q: Vec<String> = reqwest::Url::parse(&to)
        .unwrap()
        .query_pairs()
        .map(|(k, _)| k.into_owned())
        .collect();
    assert_eq!(q, ["code", "state", "next"], "{to}");
    assert!(sets_session(&site.redeem(&aid, &to).await));
}

/// A tab's hand-back sets its pass only beside the state it names: in
/// another browser it sets nothing, spends the code, and sends the browser
/// to an address that holds neither code nor state, which sends it on to
/// sign in.
#[tokio::test]
async fn a_pass_is_set_only_beside_its_state() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    for held in [Some("another-browsers-state"), None] {
        let (_, src) = site.code(&owner, &aid, json!({"next": "/a.css"})).await;
        let r = site.redeem_as(&aid, &src, held).await;
        assert_eq!(r.status(), 302, "{held:?}");
        assert!(!sets_session(&r));
        assert_eq!(r.headers()[LOCATION], "/_clax/session?next=%2Fa.css");
        let r = site
            .on_site(&aid, "/_clax/session?next=%2Fa.css", None)
            .await;
        assert_eq!(r.status(), 302);
        assert!(
            r.headers()[LOCATION]
                .to_str()
                .unwrap()
                .contains("/site-signin?")
        );
        assert!(
            !sets_session(&site.redeem(&aid, &src).await),
            "spent by the visit that set nothing"
        );
    }
}

/// A framed redemption that fails (here: a frame the browser sends no
/// cookies) spends its code and answers a redirect, never a document at
/// the address that holds the code; the document the frame then gets
/// (the no-cookie page) is at an address without one.
#[tokio::test]
async fn a_framed_redemption_that_fails_answers_no_document_at_the_codes_address() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let (_, src) = site
        .code(&owner, &aid, json!({"next": "/_clax/v/1/"}))
        .await;
    let path = &src[src.find("/_clax/session").unwrap()..];
    let frame = |p: &str| {
        site.raw
            .get(format!("{}{p}", site.ts.base))
            .header(HOST, site.site_host(&aid))
            .header("sec-fetch-dest", "iframe")
            .header("sec-fetch-mode", "navigate")
            .send()
    };
    let r = frame(path).await.unwrap();
    assert_eq!(r.status(), 302);
    assert!(!sets_session(&r));
    let to = r.headers()[LOCATION].to_str().unwrap().to_string();
    assert_eq!(to, "/_clax/session?next=%2F_clax%2Fv%2F1%2F");
    let r = frame(&to).await.unwrap();
    assert_eq!(r.status(), 200);
    assert!(r.text().await.unwrap().contains("clax:no-cookie"));
    assert!(
        !sets_session(&site.redeem(&aid, &src).await),
        "spent by the frame that had no cookies"
    );
}

/// A state cookie counts only as the site issued it: a secret it signed
/// for this clax, not expired, whose hash the address names. What an
/// address, the start page or the pass request carries (the hash) works
/// as no cookie; a value planted in the cookie (`document.cookie`), one
/// issued for another clax, one past its life, or no cookie at all, sets
/// nothing.
#[tokio::test]
async fn a_state_cookie_counts_only_as_the_site_issued_it() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let other_aid = site.artifact("Other").await;
    let try_with = |hash: String, cookie: Option<String>| {
        let (site, owner, aid) = (&site, &owner, aid.clone());
        async move {
            let (_, src) = site.code(owner, &aid, json!({"state": hash})).await;
            let r = site.redeem_as(&aid, &src, cookie.as_deref()).await;
            assert_eq!(r.status(), 302);
            let to = r.headers()[LOCATION].to_str().unwrap().to_string();
            assert!(!to.contains("code="), "{to}");
            sets_session(&r)
        }
    };
    // The start page hands out the hash; the cookie holds the secret.
    let r = site
        .raw
        .get(format!("{}/_clax/session/start?next=%2F", site.ts.base))
        .header(HOST, site.site_host(&aid))
        .header("sec-fetch-dest", "iframe")
        .send()
        .await
        .unwrap();
    let secret = r.headers()[SET_COOKIE]
        .to_str()
        .unwrap()
        .strip_prefix("clax_site_state=")
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let body = r.text().await.unwrap();
    let hash = clax_http::site_access::state_hash(&secret);
    assert!(body.contains(&format!("\"state\":\"{hash}\"")), "{body}");
    assert!(!body.contains(&secret), "{body}");
    // The hash as the cookie: what a page that read the address or the
    // start page, or a server it told, holds.
    assert!(!try_with(hash.clone(), Some(hash.clone())).await);
    // A sign-in redirect's address names the hash, never the secret.
    let r = site
        .raw
        .get(format!("{}/", site.ts.base))
        .header(HOST, site.site_host(&aid))
        .header(ACCEPT, "text/html")
        .send()
        .await
        .unwrap();
    let to = r.headers()[LOCATION].to_str().unwrap().to_string();
    let named: String = reqwest::Url::parse(&to)
        .unwrap()
        .query_pairs()
        .find(|(k, _)| k == "state")
        .unwrap()
        .1
        .into_owned();
    let set = r.headers()[SET_COOKIE].to_str().unwrap();
    let issued = set
        .strip_prefix("clax_site_state=")
        .unwrap()
        .split(';')
        .next()
        .unwrap();
    assert_eq!(named, clax_http::site_access::state_hash(issued));
    assert!(!to.contains(issued), "{to}");
    assert!(!try_with(named.clone(), Some(named)).await);
    // Planted: a value the site never signed, with the hash it names.
    let planted = "planted-by-the-page".to_string();
    assert!(!try_with(clax_http::site_access::state_hash(&planted), Some(planted)).await);
    // Issued for another clax.
    let theirs = site.ts.site_state(&other_aid);
    assert!(!try_with(theirs.hash(), Some(theirs.secret.clone())).await);
    // The right hash and no cookie.
    let mine = site.ts.site_state(&aid);
    assert!(!try_with(mine.hash(), None).await);
    // Past its life (ten minutes), though its code is fresh.
    site.clock.advance(clax_http::site_access::STATE_TTL_SECS);
    assert!(!try_with(mine.hash(), Some(mine.secret.clone())).await);
    // And as issued, it does.
    let fresh = site.ts.site_state(&aid);
    assert!(try_with(fresh.hash(), Some(fresh.secret)).await);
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
    let st = site.state(&aid);
    let sh = st.hash();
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
            &format!("/site-signin?host={host}&next=%2Fa.css&state={sh}"),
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
async fn a_pass_is_for_one_artifact() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let (a, b) = (site.artifact("A").await, site.artifact("B").await);
    // B's app object holds its generation: it serves B's own pass.
    let (_, src) = site.code(&owner, &b, json!({})).await;
    let bs = site.session(&b, &src).await;
    assert_eq!(site.on_site(&b, "/", Some(&bs)).await.status(), 200);
    // A's pass reads A's site alone: B's app object refuses it.
    let (_, src) = site.code(&owner, &a, json!({})).await;
    let cookie = site.session(&a, &src).await;
    assert_eq!(site.on_site(&a, "/", Some(&cookie)).await.status(), 200);
    assert_eq!(site.on_site(&b, "/", Some(&cookie)).await.status(), 401);
}

/// A pass is served for its session's life; a page load past an hour from
/// its proof goes to `/site-signin` for a new one, while the page's other
/// requests are still served.
#[tokio::test]
async fn a_page_load_past_the_passs_reproof_goes_to_sign_in() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let cookie = site.site_cookie(&owner, &aid).await;
    let page = |cookie: &str| {
        let r = site
            .raw
            .get(format!("{}/", site.ts.base))
            .header(HOST, site.site_host(&aid))
            .header(ACCEPT, "text/html")
            .header("sec-fetch-mode", "navigate")
            .header(COOKIE, cookie.to_string());
        async move { r.send().await.unwrap() }
    };
    assert_eq!(page(&cookie).await.status(), 200);
    site.clock.advance(3601);
    let r = page(&cookie).await;
    assert_eq!(r.status(), 302);
    assert!(
        r.headers()[LOCATION]
            .to_str()
            .unwrap()
            .contains("/site-signin?")
    );
    assert_eq!(
        site.on_site(&aid, "/a.css", Some(&cookie)).await.status(),
        200
    );
}

#[tokio::test]
async fn next_never_leaves_the_site_host() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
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
    let st = site.state(&aid);
    let sh = st.hash();
    let host = site.site_host(&aid);
    let at = |b: &Browser, q: String| {
        let r = site.public(
            b,
            reqwest::Method::GET,
            &format!("/site-signin?{q}&state={sh}"),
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
}

#[tokio::test]
async fn a_frame_starts_its_handshake_with_a_state_its_pass_is_set_beside() {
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
    let secret = set
        .strip_prefix("clax_site_state=")
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let state = clax_http::site_access::state_hash(&secret);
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
        .header(COOKIE, format!("clax_site_state={secret}"))
        .send()
        .await
        .unwrap();
    assert!(
        again.headers()[SET_COOKIE]
            .to_str()
            .unwrap()
            .starts_with(&format!("clax_site_state={secret};"))
    );
    // The shell gets a code for a pass and sends the frame to redeem it
    // beside its state cookie, which a frame's keeps for those tabs.
    let v: Value = ts
        .authed(
            ts.client
                .post(format!("{}/api/artifacts/{aid}/pass", ts.base)),
        )
        .json(&json!({"state": state}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let code = v["code"].as_str().expect("a code");
    let r = raw
        .get(format!(
            "{}/_clax/session?code={code}&state={state}&next=%2F_clax%2Fv%2F1%2F",
            ts.base
        ))
        .header(HOST, ts.site_host(&aid))
        .header("sec-fetch-dest", "iframe")
        .header(COOKIE, format!("clax_site_state={secret}"))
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
    // A code redeemed with no cookie at all (the browser keeps the
    // frame's cookies from the site) gets no document at its address: a
    // redirect to one without the code.
    let r = get(
        "/_clax/session?code=nope&next=%2F_clax%2Fv%2F1%2F",
        true,
        None,
    )
    .await;
    assert_eq!(r.status(), 302);
    assert_eq!(
        r.headers()[LOCATION],
        "/_clax/session?next=%2F_clax%2Fv%2F1%2F"
    );
    // The redemption's redirect to the page, and that address: the frame
    // is told.
    for path in ["/_clax/v/1/", "/_clax/session?next=%2F_clax%2Fv%2F1%2F"] {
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
    site.ts.set_world(&aid, true).await;
    let r = site.on_site(&aid, "/a.css", None).await;
    assert_eq!(r.status(), 200);
    // An open site's files are public, revalidated on every request.
    assert_eq!(r.headers()["cache-control"], "public, no-cache");
    let r = site.on_site(&aid, "/_clax/v/1/a.css", None).await;
    assert_eq!(r.headers()["cache-control"], "public, no-cache");
    site.ts.set_world(&aid, false).await;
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
    let sh = site.state(&aid).hash();
    site.site_access(&owner, &aid, "world").await;
    // "Open site" goes through /site-signin, which makes the owner's site
    // session there too.
    let host = site.site_host(&aid);
    let r = site
        .public(
            &owner,
            reqwest::Method::GET,
            &format!("/site-signin?host={host}&next=%2F&state={sh}"),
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
        assert_eq!(v["confirmed"], true, "a share takes nothing away: {v}");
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
const REPROOF: (u16, &str) = (4401, "reproof");

/// How [`HeldShell`] answers a renewal.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Renewals {
    /// As the clax's shell object does.
    Answered,
    /// Not at all, as a shell object not reached.
    Unanswered,
    /// Each refused.
    Refused,
}

/// The daemon's shell objects, with the renewals they answer as `mode`
/// says, counting those asked.
struct HeldShell {
    inner: Arc<dyn clax_http::access_host::AccessHost>,
    mode: std::sync::Mutex<Renewals>,
    asked: std::sync::atomic::AtomicUsize,
    /// Told at each renewal asked while not [`Renewals::Answered`].
    told: tokio::sync::Notify,
}

#[async_trait::async_trait]
impl clax_http::access_host::AccessHost for HeldShell {
    async fn call(
        &self,
        aid: &clax_core::ArtifactId,
        op: clax_http::access_host::AccessOp,
    ) -> clax_core::Result<clax_http::access_host::AccessReply> {
        use clax_core::access::messages::{Renewed, ToApp, ToShell};
        use clax_http::access_host::AccessOp;
        let mode = *self.mode.lock().unwrap();
        let AccessOp::App { messages } = op else {
            return self.inner.call(aid, op).await;
        };
        if mode == Renewals::Answered {
            return self.inner.call(aid, AccessOp::App { messages }).await;
        }
        let (renewals, rest): (Vec<ToShell>, Vec<ToShell>) = messages
            .into_iter()
            .partition(|m| matches!(m, ToShell::Renew { .. }));
        self.asked
            .fetch_add(renewals.len(), std::sync::atomic::Ordering::SeqCst);
        self.told.notify_waiters();
        let mut reply = if rest.is_empty() {
            clax_http::access_host::AccessReply::default()
        } else {
            self.inner
                .call(aid, AccessOp::App { messages: rest })
                .await?
        };
        if mode == Renewals::Refused {
            for m in renewals {
                if let ToShell::Renew { pass, generation } = m {
                    reply.to_app.push(ToApp::Renewed(Renewed {
                        pass,
                        generation,
                        renewed: None,
                    }));
                }
            }
        }
        Ok(reply)
    }

    async fn ensure_moved(&self, aid: &clax_core::ArtifactId) -> clax_core::Result<()> {
        self.inner.ensure_moved(aid).await
    }

    async fn erase(&self, aid: &clax_core::ArtifactId) -> clax_core::Result<()> {
        self.inner.erase(aid).await
    }
}

/// A site whose shell objects answer renewals as its [`HeldShell`] says.
async fn site_with_held_shell() -> (Site, Arc<HeldShell>) {
    let held = std::sync::OnceLock::new();
    let site = Site::new_with(|s| {
        let shell = Arc::new(HeldShell {
            inner: s.access.clone(),
            mode: std::sync::Mutex::new(Renewals::Answered),
            asked: std::sync::atomic::AtomicUsize::new(0),
            told: tokio::sync::Notify::new(),
        });
        s.access = shell.clone();
        let _ = held.set(shell);
    })
    .await;
    (site, held.into_inner().expect("the shell"))
}

/// Reads `ws`'s frames until the ack of `id`: the room messages before it,
/// by topic.
async fn messages_until_ack(ws: &mut Ws, id: u64) -> Vec<String> {
    use tokio_tungstenite::tungstenite::Message;
    let mut seen = Vec::new();
    loop {
        match ws.next().await.expect("a frame").expect("readable") {
            Message::Text(t) => {
                let v: Value = serde_json::from_str(t.as_str()).unwrap();
                if v["t"] == "ack" && v["id"] == id {
                    return seen;
                }
                if v["t"] == "msg" {
                    seen.push(v["msg"]["topic"].as_str().unwrap_or_default().to_string());
                }
            }
            Message::Close(c) => panic!("closed: {c:?}"),
            _ => continue,
        }
    }
}

/// Sends `ws` room message `topic` with ack `id`.
async fn emit(ws: &mut Ws, topic: &str, id: u64) {
    use futures::SinkExt;
    use tokio_tungstenite::tungstenite::Message;
    ws.send(Message::Text(
        json!({"t": "emit", "room": null, "topic": topic, "data": {}, "id": id})
            .to_string()
            .into(),
    ))
    .await
    .expect("sent");
}

/// Waits until `shell` was asked for `n` renewals in all.
async fn renewals_asked(shell: &HeldShell, n: usize) {
    loop {
        let told = shell.told.notified();
        tokio::pin!(told);
        told.as_mut().enable();
        if shell.asked.load(std::sync::atomic::Ordering::SeqCst) >= n {
            return;
        }
        told.await;
    }
}

/// The room messages `ws` takes before the ack of a join it sends with
/// `id`, by topic.
async fn probe(ws: &mut Ws, id: u64) -> Vec<String> {
    use futures::SinkExt;
    use tokio_tungstenite::tungstenite::Message;
    ws.send(Message::Text(
        json!({"t": "join", "id": id, "room": "probe"})
            .to_string()
            .into(),
    ))
    .await
    .expect("sent");
    messages_until_ack(ws, id).await
}

/// Reads `ws` until it took room message `topic` and the ack of `id`, in
/// either order.
async fn takes_message_and_ack(ws: &mut Ws, topic: &str, id: u64) {
    use tokio_tungstenite::tungstenite::Message;
    let (mut message, mut ack) = (false, false);
    while !(message && ack) {
        match ws.next().await.expect("a frame").expect("readable") {
            Message::Text(t) => {
                let v: Value = serde_json::from_str(t.as_str()).unwrap();
                ack |= v["t"] == "ack" && v["id"] == id;
                message |= v["t"] == "msg" && v["msg"]["topic"] == topic;
            }
            Message::Close(c) => panic!("closed: {c:?}"),
            _ => continue,
        }
    }
}

/// Reads `ws` until it took room message `topic`.
async fn takes_message(ws: &mut Ws, topic: &str) {
    use tokio_tungstenite::tungstenite::Message;
    loop {
        match ws.next().await.expect("a frame").expect("readable") {
            Message::Text(t) => {
                let v: Value = serde_json::from_str(t.as_str()).unwrap();
                if v["t"] == "msg" && v["msg"]["topic"] == topic {
                    return;
                }
            }
            Message::Close(c) => panic!("closed: {c:?}"),
            _ => continue,
        }
    }
}

/// A site room socket whose pass's renewal goes unanswered is held (rule
/// 10): what its page sends is taken, and what its room carries is sent,
/// only once the renewal is answered; a refusal closes it with neither.
#[tokio::test]
async fn a_held_room_socket_neither_sends_nor_takes_until_its_renewal_is_answered() {
    for refused in [false, true] {
        let (site, shell) = site_with_held_shell().await;
        let owner = site.owner().await;
        let aid = site.room_artifact("Board").await;
        let (_mia, mia_pid) = site.member(&owner, "Mia").await;
        let mias = site.share(&owner, &aid, &mia_pid).await;
        let first = site.site_cookie(&owner, &aid).await;
        let mut held = site.holder_room(&aid, &first, "000000000000000h").await;
        // Renewals go unanswered; removing Mia's share raises the
        // generation, past which the socket's pass asks to be renewed.
        *shell.mode.lock().unwrap() = Renewals::Unanswered;
        let (s, v) = site
            .send(
                &owner,
                reqwest::Method::DELETE,
                &format!("/api/hosted/artifacts/{aid}/shares/{mias}"),
                Value::Null,
            )
            .await;
        assert_eq!(s, 200, "{v}");
        // Its check asks in each of its rounds (twice in the first) and,
        // none answered, holds it.
        renewals_asked(&shell, clax_http::app_access::ROUNDS + 1).await;
        // A socket on a pass of the new generation is not held.
        let fresh = site.site_cookie(&owner, &aid).await;
        let mut other = site.holder_room(&aid, &fresh, "000000000000000o").await;
        // Both pages send; the other takes nothing from the held one.
        emit(&mut held, "from-held", 1).await;
        emit(&mut other, "from-other", 2).await;
        let mut seen = messages_until_ack(&mut other, 2).await;
        seen.extend(probe(&mut other, 7).await);
        assert!(
            !seen.iter().any(|t| t == "from-held"),
            "nothing from the held socket: {seen:?}"
        );
        // The renewal is answered (or refused) at the socket's next check.
        *shell.mode.lock().unwrap() = if refused {
            Renewals::Refused
        } else {
            Renewals::Answered
        };
        site.ts.state.events.publish(clax_core::Event::SiteAccess {
            artifact_id: aid.clone(),
            world: false,
        });
        if refused {
            assert_eq!(closed(&mut held).await, (4403, "revoked".to_string()));
            let seen = probe(&mut other, 8).await;
            assert!(
                !seen.iter().any(|t| t == "from-held"),
                "a refused socket's frames are never taken: {seen:?}"
            );
        } else {
            // What its room carried waited for it, and what it sent goes on.
            takes_message_and_ack(&mut held, "from-other", 1).await;
            takes_message(&mut other, "from-held").await;
        }
    }
}

/// A site room socket a host reopens (a Durable Object waking) on a pass
/// its app object took a larger generation than while it slept, whose
/// renewal goes unanswered, is held (rule 10), not closed: its host is
/// given what to check it again by. Once the renewal is answered it opens.
#[tokio::test]
async fn a_site_room_socket_reopened_stale_while_its_renewal_is_unanswered_is_held() {
    use clax_http::identity::SocketCredentials;
    use clax_http::site_access::SiteCredentials;
    use clax_server::routes::room::{self, RoomStep, Standing};
    let (site, shell) = site_with_held_shell().await;
    let owner = site.owner().await;
    let aid = site.room_artifact("Board").await;
    let (_mia, mia_pid) = site.member(&owner, "Mia").await;
    let mias = site.share(&owner, &aid, &mia_pid).await;
    let cookie = site.site_cookie(&owner, &aid).await;
    let value = cookie.split_once('=').unwrap().1;
    let pass = SiteCredentials::Pass(value.split_once('.').unwrap().1.to_string());
    *shell.mode.lock().unwrap() = Renewals::Unanswered;
    let (st, v) = site
        .send(
            &owner,
            reqwest::Method::DELETE,
            &format!("/api/hosted/artifacts/{aid}/shares/{mias}"),
            Value::Null,
        )
        .await;
    assert_eq!(st, 200, "{v}");
    let s = &site.ts.state;
    let none = SocketCredentials::default();
    let check = match room::reopen(s, &aid, "000000000000000o", &[], &none, Some(&pass)).await {
        Some(Err(RoomStep::Recheck(check))) => check,
        Some(Ok(_)) => panic!("opened while its renewal is unanswered"),
        Some(Err(other)) => panic!("closed: {other:?}"),
        None => panic!("closed as gone"),
    };
    assert_eq!(check.site, Some(pass.clone()));
    *shell.mode.lock().unwrap() = Renewals::Answered;
    assert_eq!(check.standing(s).await, Standing::Stays);
    assert!(matches!(
        room::reopen(s, &aid, "000000000000000o", &[], &none, Some(&pass)).await,
        Some(Ok(_))
    ));
}

/// Two room sockets on one pass, both checked again when the site's
/// generation is raised while the renewal goes unanswered: both are held,
/// and once it is answered neither closes, and each takes what the other
/// sends.
#[tokio::test]
async fn two_sockets_on_one_pass_outlive_a_generation_raise() {
    let (site, shell) = site_with_held_shell().await;
    let owner = site.owner().await;
    let aid = site.room_artifact("Board").await;
    let (_mia, mia_pid) = site.member(&owner, "Mia").await;
    let mias = site.share(&owner, &aid, &mia_pid).await;
    let cookie = site.site_cookie(&owner, &aid).await;
    let mut one = site.holder_room(&aid, &cookie, "000000000000000a").await;
    let mut two = site.holder_room(&aid, &cookie, "000000000000000b").await;
    // Removing Mia's share raises the generation; the renewal it asks for
    // goes unanswered meanwhile.
    *shell.mode.lock().unwrap() = Renewals::Unanswered;
    let (s, v) = site
        .send(
            &owner,
            reqwest::Method::DELETE,
            &format!("/api/hosted/artifacts/{aid}/shares/{mias}"),
            Value::Null,
        )
        .await;
    assert_eq!(s, 200, "{v}");
    renewals_asked(&shell, clax_http::app_access::ROUNDS + 1).await;
    *shell.mode.lock().unwrap() = Renewals::Answered;
    site.ts.state.events.publish(clax_core::Event::SiteAccess {
        artifact_id: aid.clone(),
        world: false,
    });
    stays_open(&mut one).await;
    stays_open(&mut two).await;
    emit(&mut one, "from-one", 1).await;
    takes_message(&mut two, "from-one").await;
    emit(&mut two, "from-two", 2).await;
    takes_message(&mut one, "from-two").await;
}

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

/// A site room socket closes at the hard limit of the pass it lives by,
/// with no other event: the sweep runs its app object's alarm, which
/// checks it again. It closes to connect again (4401 `reproof`), and the
/// pass the browser holds by then connects it.
#[tokio::test]
async fn a_site_room_socket_closes_at_its_pass_hard_limit_with_no_other_event() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.room_artifact("Board").await;
    let cookie = site.site_cookie(&owner, &aid).await;
    let mut ws = site.holder_room(&aid, &cookie, "000000000000000a").await;
    site.clock.advance(clax_core::access::HARD_LIMIT_S - 60);
    site.ts.state.sweep().await;
    stays_open(&mut ws).await;
    site.clock.advance(61);
    site.ts.state.sweep().await;
    let (code, reason) = closed(&mut ws).await;
    assert_eq!((code, reason.as_str()), REPROOF);
    let fresh = site.site_cookie(&owner, &aid).await;
    let mut again = site.holder_room(&aid, &fresh, "000000000000000a").await;
    stays_open(&mut again).await;
}

/// Each message a site room socket carries is judged against its pass's
/// hard limit (rule 10): past it, with its alarm not rung yet, what its
/// page sends is not taken and the socket closes to connect again (4401
/// `reproof`), on the daemon's loop and on a socket its host holds.
#[tokio::test]
async fn a_site_room_socket_carries_nothing_past_its_hard_limit_before_its_alarm_rings() {
    use clax_http::identity::SocketCredentials;
    use clax_http::site_access::SiteCredentials;
    use clax_server::routes::room::{self, Offer};
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.room_artifact("Board").await;
    let cookie = site.site_cookie(&owner, &aid).await;
    let mut ws = site.holder_room(&aid, &cookie, "000000000000000a").await;
    let value = cookie.split_once('=').unwrap().1;
    let pass = SiteCredentials::Pass(value.split_once('.').unwrap().1.to_string());
    let none = SocketCredentials::default();
    let Some(Ok((mut kept, _))) = room::reopen(
        &site.ts.state,
        &aid,
        "000000000000000k",
        &[],
        &none,
        Some(&pass),
    )
    .await
    else {
        panic!("the owner's socket reopens");
    };
    let join = json!({"t": "join", "id": 1, "room": "probe"}).to_string();
    site.clock.advance(clax_core::access::HARD_LIMIT_S);
    assert!(matches!(kept.offer(&join), Offer::Taken(_)));
    stays_open(&mut ws).await;
    site.clock.advance(1);
    assert_eq!(kept.offer(&join), Offer::Close(REPROOF.0, REPROOF.1));
    closes_on_its_next_message(&mut ws).await;
}

/// That `ws` closes to connect again (4401 `reproof`) on the join it sends,
/// with no ack before.
async fn closes_on_its_next_message(ws: &mut Ws) {
    use futures::SinkExt;
    use tokio_tungstenite::tungstenite::Message;
    ws.send(Message::Text(
        json!({"t": "join", "id": 8, "room": "probe"})
            .to_string()
            .into(),
    ))
    .await
    .expect("sent");
    loop {
        match ws.next().await.expect("a frame").expect("readable") {
            Message::Text(t) => {
                let v: Value = serde_json::from_str(t.as_str()).unwrap();
                assert!(v["t"] != "ack", "nothing taken: {v}");
            }
            Message::Close(c) => {
                let c = c.expect("a close frame");
                assert_eq!((u16::from(c.code), c.reason.as_str()), REPROOF);
                return;
            }
            _ => continue,
        }
    }
}

/// A site room socket acts on what was published before a room frame
/// ahead of the frame: a change published and a frame sent at once close
/// the socket with the frame unsent. Each round makes both ready before
/// the socket's loop looks again; a loop that picked among them at random
/// would send the frame in about half the rounds.
#[tokio::test]
async fn a_site_room_socket_acts_on_a_change_before_a_frame_ready_with_it() {
    use clax_realtime::room::Who;
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.room_artifact("Board").await;
    let cookie = site.site_cookie(&owner, &aid).await;
    let s = &site.ts.state;
    let (member, _rx) = s.rooms.enter(
        &aid,
        None,
        Who {
            peer: "000000000000000z".into(),
            by: None,
            viewer: None,
        },
    );
    for round in 0..32u32 {
        let peer = format!("{round:016x}");
        let mut ws = site.holder_room(&aid, &cookie, &peer).await;
        stays_open(&mut ws).await;
        s.events.publish(clax_core::Event::ArtifactDeleted {
            artifact_id: aid.clone(),
        });
        member.emit("after".into(), None);
        use tokio_tungstenite::tungstenite::Message;
        loop {
            match ws.next().await.expect("a frame").expect("readable") {
                Message::Text(t) => {
                    let v: Value = serde_json::from_str(t.as_str()).unwrap();
                    assert!(
                        !(v["t"] == "msg" && v["msg"]["topic"] == "after"),
                        "round {round}: the frame went out before the change closed it"
                    );
                }
                Message::Close(c) => {
                    let c = c.expect("a close frame");
                    assert_eq!((u16::from(c.code), c.reason.as_str()), REVOKED);
                    break;
                }
                _ => continue,
            }
        }
    }
}

/// A framed page whose pass the shell makes again in the background
/// (every 50 minutes, by the frame's own handshake in a hidden frame) is
/// still served past the hour after a generation raise, which the pass it
/// first had is not; its room socket, living by that first pass, closes
/// to connect again (4401 `reproof`) and connects with the fresh one.
#[tokio::test]
async fn a_pass_made_again_in_the_background_outlives_the_hour_and_a_generation_raise() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.room_artifact("Board").await;
    let (sam, sam_pid) = site.member(&owner, "Sam").await;
    let (_mia, mia_pid) = site.member(&owner, "Mia").await;
    site.share(&owner, &aid, &sam_pid).await;
    let mias = site.share(&owner, &aid, &mia_pid).await;
    let first = site.site_cookie(&sam, &aid).await;
    let mut ws = site.holder_room(&aid, &first, "000000000000000s").await;
    site.clock.advance(50 * 60);
    let fresh = site.site_cookie(&sam, &aid).await;
    site.clock.advance(20 * 60);
    // A change that takes access away from someone else raises the
    // generation: Mia's share is removed.
    let (s, v) = site
        .send(
            &owner,
            reqwest::Method::DELETE,
            &format!("/api/hosted/artifacts/{aid}/shares/{mias}"),
            Value::Null,
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let (code, reason) = closed(&mut ws).await;
    assert_eq!((code, reason.as_str()), REPROOF);
    assert_eq!(site.on_site(&aid, "/", Some(&fresh)).await.status(), 200);
    assert_ne!(
        site.on_site(&aid, "/", Some(&first)).await.status(),
        200,
        "proved 70 minutes ago: renewed only with a ticket"
    );
    let mut again = site.holder_room(&aid, &fresh, "000000000000000s").await;
    stays_open(&mut again).await;
}

/// A site room socket whose pass was renewed in place lives by the
/// renewed pass and is checked by it from then on (rules 10 and 12): past
/// the hour after it connected, a check its own pass would fail (its
/// renewal needs a ticket) finds the renewed one current, and it stays.
#[tokio::test]
async fn a_site_room_socket_lives_by_its_renewed_pass() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.room_artifact("Board").await;
    let (sam, sam_pid) = site.member(&owner, "Sam").await;
    let (mia, mia_pid) = site.member(&owner, "Mia").await;
    site.share(&owner, &aid, &sam_pid).await;
    let mias = site.share(&owner, &aid, &mia_pid).await;
    let first = site.site_cookie(&sam, &aid).await;
    let mut ws = site.holder_room(&aid, &first, "000000000000000s").await;
    site.clock.advance(10 * 60);
    // Mia's share removed raises the generation: Sam's socket is renewed
    // in place.
    let (s, v) = site
        .send(
            &owner,
            reqwest::Method::DELETE,
            &format!("/api/hosted/artifacts/{aid}/shares/{mias}"),
            Value::Null,
        )
        .await;
    assert_eq!(s, 200, "{v}");
    stays_open(&mut ws).await;
    // Past the hour, someone signing out asks every holder's socket to be
    // checked: by the renewed pass, current, it stays.
    site.clock.advance(60 * 60);
    let (s, _) = site
        .send(
            &mia,
            reqwest::Method::POST,
            "/api/hosted/signout",
            json!({}),
        )
        .await;
    assert_eq!(s, 204);
    stays_open(&mut ws).await;
}

/// A site's room socket as a Durable Object holds it lives by its renewed
/// pass too, and says so once, for its host to keep in its attachment.
#[tokio::test]
async fn a_kept_site_room_socket_follows_its_renewed_pass() {
    use clax_http::identity::SocketCredentials;
    use clax_http::site_access::SiteCredentials;
    use clax_server::routes::room::{self, RoomStep};
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.room_artifact("Board").await;
    let (_mia, mia_pid) = site.member(&owner, "Mia").await;
    let mias = site.share(&owner, &aid, &mia_pid).await;
    let cookie = site.site_cookie(&owner, &aid).await;
    let value = cookie.split_once('=').unwrap().1;
    let first = SiteCredentials::Pass(value.split_once('.').unwrap().1.to_string());
    let s = &site.ts.state;
    let none = SocketCredentials::default();
    let Some(Ok((mut socket, _))) =
        room::reopen(s, &aid, "000000000000000o", &[], &none, Some(&first)).await
    else {
        panic!("the owner's socket reopens");
    };
    assert_eq!(socket.follow_pass(), None);
    let (st, _) = site
        .send(
            &owner,
            reqwest::Method::DELETE,
            &format!("/api/hosted/artifacts/{aid}/shares/{mias}"),
            Value::Null,
        )
        .await;
    assert_eq!(st, 200);
    let check = socket
        .drain()
        .into_iter()
        .find_map(|s| match s {
            RoomStep::Recheck(c) => Some(c),
            _ => None,
        })
        .expect("its check asked");
    assert_eq!(check.standing(s).await, room::Standing::Stays);
    let renewed = socket.follow_pass().expect("it lives by the renewed pass");
    assert_ne!(renewed, first);
    assert_eq!(socket.follow_pass(), None, "said once");
    assert_eq!(socket.site(), Some(&renewed));
    assert_eq!(socket.check().site, Some(renewed));
}

/// A site's room socket as a Durable Object holds it is held from the
/// moment a change to its site's access is heard, before its check is
/// asked of the shell object (rule 10): what its page sends meanwhile is
/// not taken, and nothing of its rooms is sent, until the check is judged;
/// then it goes on, or closes with neither.
#[tokio::test]
async fn a_kept_site_room_socket_is_held_from_the_change_until_its_check_is_judged() {
    use clax_http::identity::SocketCredentials;
    use clax_http::site_access::SiteCredentials;
    use clax_server::routes::room::{self, Offer, RoomStep, Standing};
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.room_artifact("Board").await;
    let (sam, sam_pid) = site.member(&owner, "Sam").await;
    let sams_share = site.share(&owner, &aid, &sam_pid).await;
    let kept = |cookie: &str| {
        let value = cookie.split_once('=').unwrap().1;
        SiteCredentials::Pass(value.split_once('.').unwrap().1.to_string())
    };
    let sams = kept(&site.site_cookie(&sam, &aid).await);
    let owners = kept(&site.site_cookie(&owner, &aid).await);
    let s = &site.ts.state;
    let none = SocketCredentials::default();
    let Some(Ok((mut sam_room, _))) =
        room::reopen(s, &aid, "000000000000000s", &[], &none, Some(&sams)).await
    else {
        panic!("Sam's socket reopens");
    };
    let Some(Ok((mut owner_room, _))) =
        room::reopen(s, &aid, "000000000000000o", &[], &none, Some(&owners)).await
    else {
        panic!("the owner's socket reopens");
    };
    let join = |id: u64| json!({"t": "join", "id": id, "room": "probe"}).to_string();
    assert!(matches!(owner_room.offer(&join(1)), Offer::Taken(_)));
    let (st, _) = site
        .send(
            &owner,
            reqwest::Method::DELETE,
            &format!("/api/hosted/artifacts/{aid}/shares/{sams_share}"),
            Value::Null,
        )
        .await;
    assert_eq!(st, 200);
    // Both hear the change at their page's next message, before any check.
    for room in [&mut sam_room, &mut owner_room] {
        assert_eq!(room.offer(&join(2)), Offer::Held);
        assert!(room.holds());
        let steps = room.drain();
        assert!(
            steps.iter().all(|s| !matches!(s, RoomStep::Send(_))),
            "nothing of its rooms is sent while its check runs: {steps:?}"
        );
        assert!(steps.iter().any(|s| matches!(s, RoomStep::Recheck(_))));
        assert_eq!(room.offer(&join(3)), Offer::Held, "still held");
    }
    let now = s.apps.now();
    let found = sam_room.check().standing(s).await;
    assert_eq!(sam_room.judge(now, found), Some((4403, "revoked")));
    let found = owner_room.check().standing(s).await;
    assert_eq!(found, Standing::Stays);
    assert_eq!(owner_room.judge(now, found), None);
    assert!(!owner_room.holds());
    assert!(matches!(owner_room.offer(&join(4)), Offer::Taken(_)));
}

impl Site {
    /// `POST /_clax/api/room/pass` on `aid`'s site from its own origin with
    /// site cookie `cookie` (rule 12): its status and answer.
    async fn present_pass(&self, aid: &str, cookie: &str) -> (u16, Value) {
        let r = self
            .raw
            .post(format!("{}/_clax/api/room/pass", self.ts.base))
            .header(HOST, self.site_host(aid))
            .header(ORIGIN, format!("http://{}", self.site_host(aid)))
            .header(COOKIE, cookie)
            .send()
            .await
            .unwrap();
        let status = r.status().as_u16();
        (status, r.json().await.unwrap_or(Value::Null))
    }
}

/// Rule 12: a framed page whose pass the shell made again in the
/// background presents it to its open room socket, which lives by it from
/// then on: past the hour of the pass it connected with, a generation raise
/// renews it in place rather than closing it to connect again; past that
/// pass's hard limit it stays, and it closes (4401 `reproof`) only at the
/// hard limit of the newer one. Another session's pass, and a request from
/// another origin, change no socket.
#[tokio::test]
async fn a_room_socket_lives_by_the_newer_pass_its_browser_presents() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.room_artifact("Board").await;
    let (sam, sam_pid) = site.member(&owner, "Sam").await;
    let (_mia, mia_pid) = site.member(&owner, "Mia").await;
    site.share(&owner, &aid, &sam_pid).await;
    let mias = site.share(&owner, &aid, &mia_pid).await;
    let first = site.site_cookie(&sam, &aid).await;
    let mut ws = site.holder_room(&aid, &first, "000000000000000s").await;
    site.clock.advance(50 * 60);
    let fresh = site.site_cookie(&sam, &aid).await;
    // The owner's pass is another session's: Sam's socket does not take it.
    let owners = site.site_cookie(&owner, &aid).await;
    assert_eq!(
        site.present_pass(&aid, &owners).await,
        (200, json!({"sockets": 0}))
    );
    // Only the site's own pages present one, and only by POST.
    let foreign = site
        .raw
        .post(format!("{}/_clax/api/room/pass", site.ts.base))
        .header(HOST, site.site_host(&aid))
        .header(ORIGIN, "http://evil.localhost")
        .header(COOKIE, &fresh)
        .send()
        .await
        .unwrap();
    assert_eq!(foreign.status(), 403);
    let get = site
        .raw
        .get(format!("{}/_clax/api/room/pass", site.ts.base))
        .header(HOST, site.site_host(&aid))
        .header(ORIGIN, format!("http://{}", site.site_host(&aid)))
        .header(COOKIE, &fresh)
        .send()
        .await
        .unwrap();
    assert_eq!(get.status(), 405);
    assert_eq!(
        site.present_pass(&aid, &fresh).await,
        (200, json!({"sockets": 1}))
    );
    assert_eq!(
        site.present_pass(&aid, &first).await,
        (200, json!({"sockets": 0})),
        "an older pass is taken by none"
    );
    site.clock.advance(20 * 60);
    let (s, v) = site
        .send(
            &owner,
            reqwest::Method::DELETE,
            &format!("/api/hosted/artifacts/{aid}/shares/{mias}"),
            Value::Null,
        )
        .await;
    assert_eq!(s, 200, "{v}");
    stays_open(&mut ws).await;
    // Past the hard limit of the pass it connected with, it stays.
    site.clock
        .advance(clax_core::access::HARD_LIMIT_S - 70 * 60 + 1);
    site.ts.state.sweep().await;
    stays_open(&mut ws).await;
    // At the newer pass's, it closes to connect again.
    site.clock.advance(50 * 60);
    site.ts.state.sweep().await;
    let (code, reason) = closed(&mut ws).await;
    assert_eq!((code, reason.as_str()), REPROOF);
}

/// A site's room socket as a Durable Object holds it follows the newer
/// pass its browser presents (rule 12), and says so once, for its host to
/// keep in its attachment: a wake reopens it by that pass.
#[tokio::test]
async fn a_kept_site_room_socket_follows_the_newer_pass_its_browser_presents() {
    use clax_http::identity::SocketCredentials;
    use clax_http::site_access::SiteCredentials;
    use clax_server::routes::room;
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.room_artifact("Board").await;
    let kept = |cookie: &str| {
        let value = cookie.split_once('=').unwrap().1;
        SiteCredentials::Pass(value.split_once('.').unwrap().1.to_string())
    };
    let first = site.site_cookie(&owner, &aid).await;
    let s = &site.ts.state;
    let none = SocketCredentials::default();
    let Some(Ok((mut socket, _))) =
        room::reopen(s, &aid, "000000000000000o", &[], &none, Some(&kept(&first))).await
    else {
        panic!("the owner's socket reopens");
    };
    assert_eq!(socket.follow_pass(), None, "nothing presented yet");
    site.clock.advance(50 * 60);
    let fresh = site.site_cookie(&owner, &aid).await;
    assert_eq!(
        site.present_pass(&aid, &fresh).await,
        (200, json!({"sockets": 1}))
    );
    assert_eq!(socket.check().site, Some(kept(&fresh)));
    assert_eq!(socket.follow_pass(), Some(kept(&fresh)));
    assert_eq!(socket.follow_pass(), None, "said once");
    assert_eq!(socket.site(), Some(&kept(&fresh)));
    assert!(
        room::reopen(s, &aid, "000000000000000p", &[], &none, socket.site())
            .await
            .is_some_and(|r| r.is_ok()),
        "a wake reopens it by the newer pass"
    );
}

/// A site room socket lives by the pass it opened with, on the socket
/// (rule 10): an unrelated access change leaves it open, used or not; the
/// holder losing the right closes it.
#[tokio::test]
async fn a_site_room_socket_lives_by_its_pass_while_its_holder_reads() {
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
    // Within the pass's re-proof, used or not, each lives on (a socket
    // whose pass is renewed past it needs a fresh ticket, which a socket
    // has none of: that page reconnects).
    site.clock.advance(50 * 60);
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
    stays_open(&mut owners).await;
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
        SiteCredentials::Pass(value.split_once('.').unwrap().1.to_string())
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
    let forged = SiteCredentials::Pass("0".repeat(64));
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
    let sh = site.state(&mias).hash();
    // Mia signs in to her own site.
    let (s, _) = site.code(&mia, &mias, json!({})).await;
    assert_eq!(s, 200);
    // The owner's browser mints no code for it.
    let (s, _) = site.code(&owner, &mias, json!({})).await;
    assert_eq!(s, 404);
    // A top-level visit is sent to the page, which is not there for them.
    let host = site.site_host(&mias);
    let r = site
        .public(
            &owner,
            reqwest::Method::GET,
            &format!("/site-signin?host={host}&next=%2F&state={sh}"),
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

/// An artifact's site rows copied to a fresh store
/// (`clax_store::Store::export_clax`, `export_holder`, `import_clax`): a
/// router over the copy answers the artifact's site, to one pass, as one
/// over the original does, and once the source stops letting its holder
/// in, so does the copy after the next import. The copy shares the
/// original's content store; the two routers share every other part of
/// their state, the app objects that decide the pass among them.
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
    let a = site.ts.store.clone();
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
    // One pass, its holder's, read through either router.
    let pass = site.site_cookie(&sam, &aid).await;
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
        let (site, over_a, over_b, pass, paths) = (&site, &over_a, &over_b, &pass, &paths);
        let aid = aid.clone();
        async move {
            for p in paths {
                let from_a = answer_of(site, over_a, &aid, p, pass).await;
                let from_b = answer_of(site, over_b, &aid, p, pass).await;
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
    site.send(&owner, reqwest::Method::PUT, &link, json!({"access": null}))
        .await;
    copy(&b);
    same("neither", 401).await;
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
    /// The drafts sent, each with its size on the wire.
    drafts_sent: std::sync::Mutex<Vec<(clax_http::site_host::DraftsCopy, usize)>>,
    /// Whether a send of drafts fails, unsent.
    drafts_failing: std::sync::atomic::AtomicBool,
    /// The batches of events relayed to the clax's server, as taken.
    relayed: std::sync::Mutex<Vec<clax_realtime::relay::RelayBatch>>,
    /// What the clax's server was sent, in order: `copy`, `relay` or
    /// `erase`, each with its artifact.
    calls: std::sync::Mutex<Vec<(&'static str, String)>>,
    /// Each clax's server's place in the instance's sequence of its events.
    order: std::sync::Mutex<std::collections::HashMap<String, clax_realtime::relay::RelayOrder>>,
    /// While set, a relay fails as an unreachable object's would.
    refuse_relays: std::sync::atomic::AtomicBool,
    /// The clax's server holds a hub, presence and seats of its own, which
    /// the relays reach ([`served_elsewhere_with`]); else they are recorded
    /// alone (its hub is the instance's).
    own_realtime: std::sync::atomic::AtomicBool,
    /// While set, the clax's server does not answer whether a write may go
    /// ahead, nor what its live view is.
    silent_seats: std::sync::atomic::AtomicBool,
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
        assert!(
            copy.keys == clax_http::site_access::VisitorKeys::of_clax(owner, aid),
            "the copy carries its artifact's own visitor keys alone"
        );
        self.sent.lock().unwrap().push((copy.clone(), moved));
        self.calls
            .lock()
            .unwrap()
            .push(("copy", aid.as_str().to_string()));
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
        self.calls
            .lock()
            .unwrap()
            .push(("erase", aid.as_str().to_string()));
        Ok(())
    }

    async fn send_drafts(
        &self,
        _aid: &clax_core::ArtifactId,
        drafts: clax_http::site_host::DraftsCopy,
    ) -> clax_core::Result<()> {
        if self
            .drafts_failing
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return Err(clax_core::CoreError::TaskFailed);
        }
        let clax = self.clax.get().unwrap();
        let wire = drafts.encode();
        let copy = clax_http::site_host::DraftsCopy::decode(&wire).unwrap();
        let whole = copy.whole;
        self.drafts_sent.lock().unwrap().push((drafts, wire.len()));
        copy.hold_in(&clax.drafts);
        if whole {
            clax.draft_pulls.taken();
        }
        Ok(())
    }

    /// As a clax's shell object takes a relay: into its own hub when it
    /// holds one; an erased one takes nothing (it answers 404, taken as
    /// done).
    async fn relay(
        &self,
        aid: &clax_core::ArtifactId,
        batch: clax_realtime::relay::RelayBatch,
    ) -> clax_core::Result<()> {
        use std::sync::atomic::Ordering;
        if self.refuse_relays.load(Ordering::SeqCst) {
            return Err(clax_core::CoreError::Io(std::io::Error::other(
                "the clax's object did not answer",
            )));
        }
        if self
            .erased
            .lock()
            .unwrap()
            .iter()
            .any(|a| a == aid.as_str())
        {
            return Ok(());
        }
        self.relayed.lock().unwrap().push(batch.clone());
        self.calls
            .lock()
            .unwrap()
            .push(("relay", aid.as_str().to_string()));
        if !self.own_realtime.load(Ordering::SeqCst) {
            return Ok(());
        }
        let mut order = self.order.lock().unwrap();
        let order = order.entry(aid.as_str().to_string()).or_default();
        clax_http::site_host::relay_in(self.clax.get().unwrap(), order, aid.as_str(), batch)
    }

    /// As a clax's shell object answers: from its own seats when it holds
    /// them; none otherwise, so the instance's decide.
    async fn may_write(
        &self,
        aid: &clax_core::ArtifactId,
        claim: &clax_core::seats::Claim,
    ) -> clax_core::Result<Option<bool>> {
        use std::sync::atomic::Ordering;
        if self.silent_seats.load(Ordering::SeqCst) {
            return Err(clax_core::CoreError::Io(std::io::Error::other(
                "the clax's object did not answer",
            )));
        }
        if !self.own_realtime.load(Ordering::SeqCst) {
            return Ok(None);
        }
        Ok(Some(
            self.clax
                .get()
                .unwrap()
                .seats
                .may_write(aid.as_str(), claim),
        ))
    }

    /// As a clax's shell object answers: its own presence and seats when
    /// it holds them; none otherwise, or while it does not answer.
    async fn live_view(
        &self,
        aid: &clax_core::ArtifactId,
        spectator: Option<String>,
    ) -> Option<clax_http::site_host::LiveView> {
        use std::sync::atomic::Ordering;
        if self.silent_seats.load(Ordering::SeqCst) || !self.own_realtime.load(Ordering::SeqCst) {
            return None;
        }
        Some(clax_http::site_host::live_view_here(
            self.clax.get().unwrap(),
            aid.as_str(),
            spectator.as_deref(),
        ))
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
    /// How often the clax's server asked for the live drafts.
    drafts_asked: std::sync::atomic::AtomicUsize,
    /// How many first passes the clax's ticket gate asked to record.
    first_passes: std::sync::atomic::AtomicUsize,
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

    /// As the Worker's instance answers a clax's ticket gate: records the
    /// session's first pass, which admits its holder and sends their rows.
    async fn first_pass(
        &self,
        call: clax_http::access_notices::FirstPass,
    ) -> clax_core::Result<clax_http::access_notices::WireRecorded> {
        self.first_passes
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let answer = clax_http::access_notices::record_first_pass(&self.instance, call).await;
        self.sync.flush_for_clax(&self.instance).await;
        answer
    }

    async fn session_reads(&self, session: &str, aid: &str) -> bool {
        let reads = clax_http::clax_link::session_reads(&self.instance.store, session, aid)
            .unwrap_or(false);
        // The instance flushes after every call from a clax, before it
        // answers, never waiting for another send (`Host::answer_clax`).
        self.sync.flush_for_clax(&self.instance).await;
        reads
    }

    async fn drafts(&self, aid: &clax_core::ArtifactId) -> bool {
        self.drafts_asked
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        clax_http::site_host::push_drafts(&self.instance, aid, true)
            .await
            .is_ok()
    }
}

/// The router of artifact `aid`'s own server in [`served_elsewhere`]'s
/// sites: the clax's state with `aid`'s own visitor keys, as the copy
/// carries them.
fn clax_for(site: &Site, sites: &ObjectSites, aid: &str) -> axum::Router {
    let mut s = sites.clax.get().unwrap().clone();
    s.site_keys = Some(clax_http::site_access::VisitorKeys::of_clax(
        &site.ts.state.token,
        &clax_core::ArtifactId::parse(aid).unwrap(),
    ));
    clax_server::router::build_router(s)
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
    served_elsewhere_on(timer, false).await
}

/// [`served_elsewhere`]; with `own_realtime`, the clax's server holds its
/// own presence, seats, live layers and stream hub, fed by its own bus and
/// by the instance's relays, as a clax's shell object on the Worker does.
async fn served_elsewhere_with(
    own_realtime: bool,
) -> (
    Site,
    Arc<ObjectSites>,
    axum::Router,
    Arc<clax_http::site_host::SiteSync>,
) {
    served_elsewhere_on(None, own_realtime).await
}

/// [`served_elsewhere_timed`] and [`served_elsewhere_with`].
async fn served_elsewhere_on(
    timer: Option<Arc<clax_testkit::ManualSleeper>>,
    own_realtime: bool,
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
        states: std::sync::Mutex::default(),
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
    // Its app object is the clax's own, as on the Worker: what it keeps
    // reaches the clax's server's sockets too.
    clax.watch_apps();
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
    if own_realtime {
        clax.presence = Arc::new(clax_core::presence::Presence::new(site.clock.clone()));
        clax.live_layers = Arc::new(clax_realtime::live_layers::LiveLayers::new(
            site.clock.clone(),
        ));
        clax.stream = clax_realtime::stream::Hub::new(clax.live_ids.clone());
        clax.seats = clax_http::seats::LiveSeats::new(
            clax_http::seats::limits_for(false, |_| None),
            site.clock.clone(),
        );
        clax.stream.listen(&clax.events);
        clax_http::seats::install(&clax);
        // A browser proves who it is there with the instance's ticket.
        clax.ticket_gate = true;
        sites
            .own_realtime
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }
    let sync = Arc::new(clax_http::site_host::SiteSync::new(&site.ts.state));
    let handing = Arc::new(Handing {
        instance: site.ts.state.clone(),
        router: clax_server::router::build_router(site.ts.state.clone()),
        sync: sync.clone(),
        handed: std::sync::Mutex::default(),
        drafts_asked: std::sync::atomic::AtomicUsize::new(0),
        first_passes: std::sync::atomic::AtomicUsize::new(0),
    });
    clax.instance_link = Some(handing.clone());
    assert!(sites.handing.set(handing).is_ok());
    let router = clax_server::router::build_router(clax.clone());
    assert!(sites.clax.set(clax).is_ok());
    assert!(sites.dir.set(dir).is_ok());
    (site, sites, router, sync)
}

/// Redeems `src` on `aid`'s site host through `router` beside
/// [`Site::state`]'s cookie: the site session's `Cookie` header, or `None` when it does not
/// redeem there.
async fn redeem_on(site: &Site, router: &axum::Router, aid: &str, src: &str) -> Option<String> {
    use tower::ServiceExt as _;
    let path = &src[src.find("/_clax/session").expect("a session address")..];
    let req = axum::http::Request::get(path)
        .header("host", site.site_host(aid))
        .header(
            "cookie",
            format!("clax_site_state={}", site.state(aid).secret),
        )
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

/// At the top level (`/site-signin`), a link viewer's code goes to the
/// site's own server too; turning the link off refuses the next request
/// there, a new version is served there, and deleting the artifact erases
/// its own server's storage and forgets its admissions.
#[tokio::test]
async fn a_link_viewers_site_served_elsewhere_follows_the_instance() {
    let (site, sites, clax, sync) = served_elsewhere().await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let st = site.state(&aid);
    let sh = st.hash();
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
            .any(|(c, _)| c.artifact == aid),
        "its copy was sent before anyone was admitted"
    );
    let host = site.site_host(&aid);
    let r = site
        .public(
            &Browser::default(),
            reqwest::Method::GET,
            &format!("/site-signin?host={host}&next=%2F&state={sh}"),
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
    let sh = site.state(aid).hash();
    let r = site
        .public(
            &Browser::default(),
            reqwest::Method::GET,
            &format!("/site-signin?host={host}&next=%2F&state={sh}"),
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
            .set_link_access_for_test(&clax_core::audit::AuditCtx::DAEMON, &off, None)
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
    // The link turned off underneath the routes reaches the clax's rows
    // (its site is its app object's to decide, which no route told).
    assert!(
        sites
            .clax
            .get()
            .unwrap()
            .store
            .clax_access(&aid)
            .unwrap()
            .unwrap()
            .link()
            .is_none(),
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
    // Its site is its app object's to decide; the clax's rows are what the
    // copy would have put back.
    assert!(
        clax_state
            .store
            .clax_access(&aid)
            .unwrap()
            .unwrap()
            .link()
            .is_some(),
        "without its sequence the late copy would have turned the link back on"
    );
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
    assert!(!st.clax_object_was_made(&did).unwrap());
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
        seq: 0,
    };
    assert!(clax_http::site_host::carries_artifact(&whole));
    clax_http::site_host::take_in(clax, whole).await.unwrap();
    assert!(clax.store.clax_holds(&id).unwrap());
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

/// Opens artifact `aid`'s site to the world, as its owner does
/// (`PATCH /api/artifacts/{aid}` with `site_access: world`).
async fn open_to_world(site: &Site, aid: &str) {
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

/// `GET /_clax/api/whoami` on `aid`'s site host through `router` with
/// visitor cookie `visitor` and what the Worker told of it (`told`, the
/// request extension the clax's object makes of the Worker's header): its
/// status, the visitor cookie it sets, if any, and the caller's ID, if it
/// answered one.
async fn whoami_of(
    site: &Site,
    router: &axum::Router,
    aid: &str,
    visitor: &str,
    told: Option<clax_http::clax_visitors::Told>,
) -> (u16, Option<String>, Option<String>) {
    use tower::ServiceExt as _;
    let host = site.site_host(aid);
    let mut req = axum::http::Request::get("/_clax/api/whoami")
        .header("host", &host)
        .header("origin", format!("http://{host}"))
        .header("cookie", format!("clax_visitor={visitor}"));
    if let Some(t) = told {
        req = req.extension(t);
    }
    let res = router
        .clone()
        .oneshot(req.body(axum::body::Body::empty()).unwrap())
        .await
        .unwrap();
    let status = res.status().as_u16();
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
    let id = serde_json::from_slice::<Value>(&body)
        .ok()
        .and_then(|v| v["id"].as_str().map(str::to_string));
    (status, set, id)
}

/// Each clax holds its own visitor keys alone. A visitor cookie the
/// instance's own keys minted keeps its visitor ID on the clax's site, the
/// cookie not replaced, by what the Worker tells of it
/// (`clax_http::clax_visitors::worker_told`), and the instance is asked
/// nothing; the clax keeps it, so the same cookie is known there while the
/// Worker cannot check it, and one it never kept is then 502, never a new
/// identity; a cookie a clax minted is that clax's alone (another clax
/// replaces it, its visitor a new one), as is one no one minted; and only a
/// clax's own server takes what the Worker tells.
#[tokio::test]
async fn an_earlier_visitor_keeps_their_id_on_a_clax_and_a_clax_s_cookie_is_its_alone() {
    use clax_http::clax_visitors::{Told, worker_told};
    let (site, sites, _clax, sync) = served_elsewhere().await;
    let _owner = site.owner().await;
    let (a, b) = (
        site.artifact("Open plan").await,
        site.artifact("Open map").await,
    );
    for aid in [&a, &b] {
        open_to_world(&site, aid).await;
    }
    sync.flush(&site.ts.state).await;
    let (at_a, at_b) = (clax_for(&site, &sites, &a), clax_for(&site, &sites, &b));
    let instance = clax_server::router::build_router(site.ts.state.clone());
    let handing = sites.handing.get().unwrap();
    let keys = clax_http::site_access::VisitorKeys::of_token(&site.ts.state.token);
    let (aid_a, aid_b) = (
        clax_core::ArtifactId::parse(&a).unwrap(),
        clax_core::ArtifactId::parse(&b).unwrap(),
    );
    let worker = |aid: &clax_core::ArtifactId, c: &str| worker_told(Some(&keys), aid, Some(c));
    // Cookies minted before each clax had its own keys.
    let (set, earlier_id) = visitor_whoami(&site, &instance, &a, None).await;
    let earlier = set.expect("the instance mints one");
    let (set, unkept_id) = visitor_whoami(&site, &instance, &a, None).await;
    let unkept = set.expect("the instance mints another");
    assert_eq!(
        worker(&aid_a, &earlier),
        Some(Told::Earlier(earlier_id.clone())),
        "the Worker names the ID the instance named"
    );
    for n in 0..2 {
        let (s, set, id) = whoami_of(&site, &at_a, &a, &earlier, worker(&aid_a, &earlier)).await;
        assert_eq!(s, 200);
        assert_eq!(
            id.as_deref(),
            Some(earlier_id.as_str()),
            "the same visitor ({n})"
        );
        assert_eq!(set, None, "the cookie is kept ({n})");
    }
    // The Worker could not check: the one kept is known, the other waits.
    let (s, set, id) = whoami_of(&site, &at_a, &a, &earlier, Some(Told::Unchecked)).await;
    assert_eq!(
        (s, set, id.as_deref()),
        (200, None, Some(earlier_id.as_str()))
    );
    let (s, set, id) = whoami_of(&site, &at_a, &a, &unkept, Some(Told::Unchecked)).await;
    assert_eq!((s, set, id), (502, None, None), "no new identity");
    let (s, set, id) = whoami_of(&site, &at_a, &a, &unkept, worker(&aid_a, &unkept)).await;
    assert_eq!(
        (s, set, id.as_deref()),
        (200, None, Some(unkept_id.as_str()))
    );
    // A cookie clax A mints is A's alone.
    let (set, mine) = visitor_whoami(&site, &at_a, &a, None).await;
    let minted = set.expect("A mints one");
    assert_eq!(worker(&aid_a, &minted), None, "A checks its own");
    let (_, set, id) = whoami_of(&site, &at_a, &a, &minted, None).await;
    assert_eq!(
        (set, id.as_deref()),
        (None, Some(mine.as_str())),
        "taken at A"
    );
    assert_eq!(worker(&aid_b, &minted), None, "no earlier visitor's at B");
    let (_, set, id) = whoami_of(&site, &at_b, &b, &minted, worker(&aid_b, &minted)).await;
    assert!(set.is_some(), "B replaces it");
    assert_ne!(id.as_deref(), Some(mine.as_str()));
    // Made-up cookies of a minted one's form: new visitors, nothing kept.
    for i in 0..3 {
        let fake = format!("{:0>22}.{:032x}", i, i);
        assert_eq!(worker(&aid_a, &fake), None);
        let (s, set, id) = whoami_of(&site, &at_a, &a, &fake, None).await;
        assert_eq!(s, 200);
        assert!(set.is_some() && id.is_some(), "a new visitor");
    }
    // A server that is no clax's own takes nothing the Worker tells.
    let (s, set, id) = whoami_of(
        &site,
        &instance,
        &a,
        "someone-elses.id",
        Some(Told::Earlier(earlier_id.clone())),
    )
    .await;
    assert_eq!(s, 200);
    assert!(set.is_some(), "a new visitor at the instance");
    assert_ne!(id.as_deref(), Some(earlier_id.as_str()));
    assert!(
        handing.handed.lock().unwrap().is_empty(),
        "nothing was handed"
    );
}

/// A clax's own server holds its site's per-artifact cap on writes by
/// those who signed in as no one: past
/// [`clax_http::hosted::Attempt::SiteWriteArtifact`]'s 600, from however
/// many client addresses, a write is 429 `rate_limited` there, before it
/// reaches its store, and nothing of it reaches the instance.
#[tokio::test]
async fn a_clax_s_own_server_caps_the_writes_to_its_site() {
    use tower::ServiceExt as _;
    let (site, sites, _clax, sync) = served_elsewhere().await;
    let _owner = site.owner().await;
    let r = site
        .ts
        .authed(site.ts.client.post(format!("{}/api/artifacts", site.ts.base)))
        .json(&json!({"contract": "clax@1.0", "title": "Guestbook",
            "capabilities": {"db": {"rules": [{"path": "data/guestbook", "read": "public", "write": "public"}]}},
            "files": {"index.html": {"content": "<h1>Guestbook</h1>", "encoding": "utf8"}}}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 201);
    let aid = r.json::<Value>().await.unwrap()["artifact"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let id = clax_core::ArtifactId::parse(&aid).unwrap();
    site.ts
        .store
        .set_site_open_to_world_for_test(&id, true)
        .unwrap();
    site.ts.state.events.publish(clax_core::Event::SiteRows {
        artifact_id: aid.clone(),
    });
    sync.flush(&site.ts.state).await;
    let clax = clax_for(&site, &sites, &aid);
    let (set, _) = visitor_whoami(&site, &clax, &aid, None).await;
    let cookie = format!("clax_visitor={}", set.unwrap());
    let host = site.site_host(&aid);
    let write = |peer: u8, n: usize| {
        let req = axum::http::Request::put(format!("/_clax/api/docs/data/guestbook/entries/e{n}"))
            .header("host", &host)
            .header("origin", format!("http://{host}"))
            .header("cookie", &cookie)
            .header("content-type", "application/json")
            .extension(axum::extract::ConnectInfo(clax_http::auth::Conn {
                peer: std::net::SocketAddr::from(([10, 0, 0, peer], 50_000)),
                local: site.ts.addr,
            }))
            .body(axum::body::Body::from(format!(
                r#"{{"data": {{"n": {n}}}}}"#
            )))
            .unwrap();
        let clax = clax.clone();
        async move {
            let res = clax.oneshot(req).await.unwrap();
            let status = res.status().as_u16();
            let body = axum::body::to_bytes(res.into_body(), 1 << 20)
                .await
                .unwrap();
            (
                status,
                serde_json::from_slice::<Value>(&body).unwrap_or(Value::Null),
            )
        }
    };
    let handed = || sites.handing.get().unwrap().handed.lock().unwrap().len();
    // Ten addresses, sixty writes each: the address cap, never the site's.
    for n in 0..600 {
        let (s, v) = write((n / 60) as u8 + 1, n).await;
        assert_eq!(s, 200, "{n}: {v}");
    }
    let (s, v) = write(11, 600).await;
    assert_eq!(s, 429, "{v}");
    assert_eq!(v["error"]["code"], "rate_limited");
    assert!(
        v["error"]["message"]
            .as_str()
            .unwrap()
            .contains("this site"),
        "the site's cap, not the address's: {v}"
    );
    assert_eq!(handed(), 0, "no write reached the instance as a request");
    site.clock.advance(10);
    let (s, _) = write(11, 601).await;
    assert_eq!(s, 200, "a write back each ten seconds");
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
    site.ts
        .store
        .set_site_open_to_world_for_test(&id, true)
        .unwrap();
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
        changes
            .iter()
            .filter_map(clax_http::clax_link::Heard::doc)
            .map(|c| c.path.as_str())
            .collect::<Vec<_>>(),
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

/// A thread event published on a clax's own server's bus (a thread
/// written at its shell object, which holds its threads) is told to the
/// instance beside its document changes, and the instance's bus carries
/// it as the clax's bus did.
#[tokio::test]
async fn a_thread_event_on_a_claxs_own_server_reaches_the_instances_bus() {
    let (site, sites, clax, sync) = served_elsewhere().await;
    let owner = site.owner().await;
    let (aid, _cookie) = owners_db_site(&site, &owner, &clax, "Notes").await;
    sync.flush(&site.ts.state).await;
    let id = clax_core::ArtifactId::parse(&aid).unwrap();
    let clax_state = sites.clax.get().unwrap();
    let heard = clax_http::clax_link::DocsHeard::new(&clax_state.events, &aid);
    let mut instance_bus = site.ts.state.events.subscribe();
    let comment = clax_core::Event::Comment {
        artifact_id: aid.clone(),
        thread_id: "t1".into(),
        comment: serde_json::json!({"id": "c1", "body": "From the shell"}),
    };
    clax_state.events.publish(comment.clone());
    let changes = heard.take();
    assert_eq!(changes.len(), 1, "{changes:?}");
    // Kept and sent as JSON.
    let changes = serde_json::from_str(&serde_json::to_string(&changes).unwrap()).unwrap();
    clax_http::clax_link::docs_changed(&site.ts.state, &id, changes)
        .await
        .unwrap();
    let mut heard_there = Vec::new();
    while let Ok(e) = instance_bus.try_recv() {
        if matches!(e.event, clax_core::Event::Comment { .. }) {
            heard_there.push(e.event);
        }
    }
    assert_eq!(heard_there, [comment]);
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

/// A world visitor's read of the artifact on a site served elsewhere is
/// the clax's own (`{artifact: {id, title, current_version,
/// capabilities}}`, read from its copy) and nothing is handed over; it
/// answers byte for byte as the instance's own site host answers the same
/// visitor, before and after its title changes. A holder's read is still
/// the instance's.
#[tokio::test]
async fn a_world_visitors_artifact_read_on_a_site_served_elsewhere_is_the_clax_s_as_the_instance_answers_it()
 {
    let (site, sites, clax, sync) = served_elsewhere().await;
    let owner = site.owner().await;
    let (aid, cookie) = owners_db_site(&site, &owner, &clax, "Guestbook").await;
    open_to_world(&site, &aid).await;
    sync.flush(&site.ts.state).await;
    let instance = clax_server::router::build_router(site.ts.state.clone());
    let (set, _) = visitor_whoami(&site, &instance, &aid, None).await;
    let visitor = format!("clax_visitor={}", set.expect("a visitor cookie"));
    let same = |when: &'static str| {
        let (site, instance, clax, aid, visitor) = (&site, &instance, &clax, &aid, &visitor);
        async move {
            let there = answer_of(site, instance, aid, "/_clax/api/artifact", visitor).await;
            let here = answer_of(site, clax, aid, "/_clax/api/artifact", visitor).await;
            assert_eq!(
                there.0,
                200,
                "{when}: {}",
                String::from_utf8_lossy(&there.2)
            );
            assert_eq!((here.0, &here.1), (there.0, &there.1), "{when}");
            assert!(
                here.2 == there.2,
                "{when}: {} != {}",
                String::from_utf8_lossy(&here.2),
                String::from_utf8_lossy(&there.2)
            );
            let v: Value = serde_json::from_slice(&here.2).unwrap();
            assert_eq!(v["artifact"]["id"], aid.as_str(), "{when}: {v}");
        }
    };
    same("declared").await;
    // A new title reaches the copy, and its answer follows.
    let r = site
        .ts
        .authed(
            site.ts
                .client
                .patch(format!("{}/api/artifacts/{aid}", site.ts.base)),
        )
        .json(&json!({"title": "Guestbook, renamed"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200, "{}", r.text().await.unwrap());
    sync.flush(&site.ts.state).await;
    same("renamed").await;
    let handing = sites.handing.get().unwrap();
    assert!(
        handing.handed.lock().unwrap().is_empty(),
        "a visitor's read is handed over: {:?}",
        handing.handed.lock().unwrap()
    );
    // The owner's own read on the same site is still the instance's.
    let (s, _) = on_clax(
        &site,
        &clax,
        &aid,
        "GET",
        "/_clax/api/artifact",
        &cookie,
        None,
    )
    .await;
    assert_eq!(s, 200);
    assert_eq!(
        handing.handed.lock().unwrap().as_slice(),
        ["GET /_clax/api/artifact"]
    );
}

/// An agent's draft revision, which the instance holds in memory, is
/// served on a site served elsewhere by the clax's own server, from the
/// live drafts the instance sent it: whole at its first send, then at
/// each revision and end what changed. It answers as the instance does;
/// a revised draft's old token and an ended draft are no longer held
/// there, and the instance answers them 404.
#[tokio::test]
async fn a_draft_on_a_site_served_elsewhere_is_the_clax_s_own_from_what_the_instance_sent() {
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
    let handing = sites.handing.get().unwrap();
    // The instance sent the server its drafts whole: it asks for none.
    let here = answer_of(&site, &clax, &aid, &url, &cookie).await;
    assert_eq!(here.0, 200, "{}", String::from_utf8_lossy(&here.2));
    assert!(String::from_utf8_lossy(&here.2).contains("Plan, drafted"));
    // The instance's own answer to the owner, as it served it handed.
    let req = axum::http::Request::get(&url)
        .header("host", site.site_host(&aid))
        .body(axum::body::Body::empty())
        .unwrap();
    let there = clax_server::routes::site::serve_handed(
        &handing.router,
        &site.ts.state,
        &clax_core::ArtifactId::parse(&aid).unwrap(),
        clax_http::site_access::SiteCaller::Holder(clax_store::site_sessions::Holder::Owner),
        req,
    )
    .await;
    assert_eq!(there.status(), 200);
    let csp = there
        .headers()
        .get_all("content-security-policy")
        .iter()
        .map(|v| v.to_str().unwrap().to_string())
        .collect::<Vec<_>>()
        .join("\n");
    let ty = there.headers()["content-type"]
        .to_str()
        .unwrap()
        .to_string();
    let body = axum::body::to_bytes(there.into_body(), 1 << 20)
        .await
        .unwrap();
    assert_eq!(here.1[0].as_deref(), Some(ty.as_str()), "its type");
    assert_eq!(here.1[1].as_deref(), Some(csp.as_str()), "its policy");
    assert!(here.2 == body.to_vec(), "its bytes");
    let again = answer_of(&site, &clax, &aid, &format!("{url}missing.css"), &cookie).await;
    assert_eq!(again.0, 404, "a path neither the draft nor its base has");
    let asked = || {
        handing
            .drafts_asked
            .load(std::sync::atomic::Ordering::SeqCst)
    };
    assert_eq!(asked(), 0, "sent them, it asked for none");
    // A revision: sent at once; the old token answers no more.
    let r = site
        .ts
        .authed(
            site.ts
                .client
                .put(format!("{}/api/sessions/{sid}/drafts/{aid}", site.ts.base)),
        )
        .json(&json!({"files": {"index.html": {"content": "<h1>Plan, drafted again</h1>", "encoding": "utf8"}}}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200, "{}", r.text().await.unwrap());
    sync.flush(&site.ts.state).await;
    assert_eq!(
        answer_of(&site, &clax, &aid, &url, &cookie).await.0,
        404,
        "the old token"
    );
    let (_, listed) = site
        .send(
            &owner,
            reqwest::Method::GET,
            &format!("/api/artifacts/{aid}/drafts"),
            Value::Null,
        )
        .await;
    let d = &listed["drafts"][0];
    let revised = format!(
        "/_clax/draft/{}/{}/",
        d["agent"].as_str().unwrap(),
        d["token"].as_str().unwrap()
    );
    let (s, b) = on_clax(&site, &clax, &aid, "GET", &revised, &cookie, None).await;
    assert_eq!(s, 200);
    assert!(String::from_utf8_lossy(&b).contains("Plan, drafted again"));
    // Its end: gone there too.
    let r = site
        .ts
        .authed(
            site.ts
                .client
                .delete(format!("{}/api/sessions/{sid}/drafts/{aid}", site.ts.base)),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    sync.flush(&site.ts.state).await;
    assert_eq!(
        answer_of(&site, &clax, &aid, &revised, &cookie).await.0,
        404,
        "ended"
    );
    assert!(
        sites
            .clax
            .get()
            .unwrap()
            .drafts
            .copies(&aid, clax_core::drafts::MAX_HELD_COPY_BYTES)
            .is_empty(),
        "the clax's server holds nothing of it"
    );
    assert_eq!(asked(), 0, "and asked none");
    // The old token and the ended draft, which it does not hold, were the
    // instance's to answer: 404 there.
    assert_eq!(
        handing.handed.lock().unwrap().as_slice(),
        [format!("GET {url}"), format!("GET {revised}")]
    );
}

/// A share added lets its person in at once: before it the clax's shell
/// object issues them no pass, after it their pass reads the site.
#[tokio::test]
async fn a_share_added_lets_its_person_in_at_once() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let (sam, sam_pid) = site.member(&owner, "Sam").await;
    let (s, src) = site.code(&sam, &aid, json!({})).await;
    assert_eq!((s, src.as_str()), (404, ""), "no pass before the share");
    site.share(&owner, &aid, &sam_pid).await;
    let (s, src) = site.code(&sam, &aid, json!({})).await;
    assert_eq!(s, 200);
    let cookie = site.session(&aid, &src).await;
    assert_eq!(site.on_site(&aid, "/", Some(&cookie)).await.status(), 200);
}

/// A share's level raised serves the person's pass at once: a raise takes
/// nothing away, so the pass they hold reads on, and the site's API reads
/// their level from the share as it is now.
#[tokio::test]
async fn a_raised_level_serves_the_pass_held_at_once() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let (sam, sam_pid) = site.member(&owner, "Sam").await;
    site.share(&owner, &aid, &sam_pid).await;
    let cookie = site.site_cookie(&sam, &aid).await;
    let (s, before) = site
        .site_api(&aid, &cookie, reqwest::Method::GET, "whoami", None)
        .await;
    assert_eq!(s, 200, "{before}");
    let shares = format!("/api/hosted/artifacts/{aid}/shares");
    let (s, v) = site
        .send(
            &owner,
            reqwest::Method::PUT,
            &shares,
            json!({"person": sam_pid, "access": "editor"}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(site.on_site(&aid, "/", Some(&cookie)).await.status(), 200);
    let (s, after) = site
        .site_api(&aid, &cookie, reqwest::Method::GET, "whoami", None)
        .await;
    assert_eq!(
        (s, after["kind"].as_str()),
        (200, Some("person")),
        "{after}"
    );
}

/// A person removed reads a site open to the world as any visitor does,
/// never as themselves; their pass of a private site is refused.
#[tokio::test]
async fn a_removed_person_reads_an_open_site_as_a_visitor() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let (sam, sam_pid) = site.member(&owner, "Sam").await;
    site.share(&owner, &aid, &sam_pid).await;
    let cookie = site.site_cookie(&sam, &aid).await;
    let (s, v) = site.site_access(&owner, &aid, "world").await;
    assert_eq!(s, 200, "{v}");
    let (s, me) = site
        .site_api(&aid, &cookie, reqwest::Method::GET, "whoami", None)
        .await;
    assert_eq!((s, me["kind"].as_str()), (200, Some("person")), "{me}");
    let (s, v) = site
        .send(
            &owner,
            reqwest::Method::DELETE,
            &format!("/api/people/{sam_pid}"),
            Value::Null,
        )
        .await;
    assert!(s == 200 || s == 204, "{s} {v}");
    let (s, me) = site
        .site_api(&aid, &cookie, reqwest::Method::GET, "whoami", None)
        .await;
    assert_eq!((s, me["kind"].as_str()), (200, Some("visitor")), "{me}");
}

/// Deleting a clax erases its app object's facts from storage.
#[tokio::test]
async fn deleting_a_clax_erases_its_app_objects_storage() {
    let site = Site::new().await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let cookie = site.site_cookie(&owner, &aid).await;
    assert_eq!(site.on_site(&aid, "/", Some(&cookie)).await.status(), 200);
    let id = clax_core::ArtifactId::parse(&aid).unwrap();
    let facts = site
        .ts
        .store
        .home()
        .artifact_dir(&id)
        .join("app-access.json");
    assert!(facts.exists(), "the app object keeps its facts");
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
    assert!(!facts.exists(), "its facts are erased");
    assert_eq!(site.on_site(&aid, "/", Some(&cookie)).await.status(), 401);
}

/// Session `sid`'s draft of `aid` with `index.html` = `html`: its agent and
/// token, as the owner lists them.
async fn draft_as(
    site: &Site,
    owner: &Browser,
    sid: &str,
    aid: &str,
    html: &str,
) -> (String, String) {
    let r = site
        .ts
        .authed(
            site.ts
                .client
                .put(format!("{}/api/sessions/{sid}/drafts/{aid}", site.ts.base)),
        )
        .json(&json!({"files": {"index.html": {"content": html, "encoding": "utf8"}}}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200, "{}", r.text().await.unwrap());
    let (s, listed) = site
        .send(
            owner,
            reqwest::Method::GET,
            &format!("/api/artifacts/{aid}/drafts"),
            Value::Null,
        )
        .await;
    assert_eq!(s, 200, "{listed}");
    let newest = listed["drafts"]
        .as_array()
        .unwrap()
        .iter()
        .max_by_key(|d| d["updated_at"].as_str().unwrap().to_string())
        .unwrap()
        .clone();
    (
        newest["agent"].as_str().unwrap().to_string(),
        newest["token"].as_str().unwrap().to_string(),
    )
}

/// A draft's revision sends the clax's server that one agent's draft, and
/// its end that agent's end: never the set. A server holds at most
/// [`clax_core::drafts::MAX_HELD_COPY_BYTES`] of draft files; a draft past
/// it is handed to the instance, which serves it.
#[tokio::test]
async fn a_revision_sends_its_draft_alone_and_a_draft_past_the_cap_is_handed() {
    let (site, sites, clax, sync) = served_elsewhere().await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let mut sids = Vec::new();
    for i in 0..5 {
        let sid = site.ts.register_session("claude", &format!("h{i}")).await["id"]
            .as_str()
            .unwrap()
            .to_string();
        sids.push(sid);
    }
    let big = |c: char| format!("<p>{}</p>", c.to_string().repeat(1_000_000));
    let mut drafted = Vec::new();
    for (i, sid) in sids.iter().enumerate() {
        drafted.push(draft_as(&site, &owner, sid, &aid, &big((b'a' + i as u8) as char)).await);
        site.clock.advance(1);
    }
    sync.flush(&site.ts.state).await;
    let sent = || sites.drafts_sent.lock().unwrap().clone();
    let first = sent();
    assert!(!first.is_empty());
    let (whole, _) = first.last().unwrap();
    assert!(whole.whole, "the first send since the start is whole");
    assert_eq!(whole.drafts.len(), 5);
    assert_eq!(
        whole.drafts.iter().filter(|d| d.files.is_none()).count(),
        1,
        "the oldest past the cap carries no files"
    );
    // A revision of one: its draft alone.
    let before = sent().len();
    let revised = draft_as(&site, &owner, &sids[2], &aid, "<p>small</p>").await;
    sync.flush(&site.ts.state).await;
    let now = sent();
    assert_eq!(now.len(), before + 1);
    let (copy, size) = &now[before];
    assert!(!copy.whole && copy.ended.is_empty());
    assert_eq!(copy.drafts.len(), 1);
    assert_eq!(copy.drafts[0].agent, revised.0);
    assert!(*size < 4096, "one small draft's bytes: {size}");
    // An end: that agent's alone.
    let r = site
        .ts
        .authed(site.ts.client.delete(format!(
            "{}/api/sessions/{}/drafts/{aid}",
            site.ts.base, sids[4]
        )))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    sync.flush(&site.ts.state).await;
    let (copy, _) = sent().last().unwrap().clone();
    assert!(!copy.whole && copy.drafts.is_empty());
    assert_eq!(copy.ended, [drafted[4].0.clone()]);
    // The oldest is held by its token alone: handed, served by the instance.
    let (s, src) = site.code(&owner, &aid, json!({"partitioned": true})).await;
    assert_eq!(s, 200);
    let cookie = redeem_on(&site, &clax, &aid, &src)
        .await
        .expect("it redeems");
    let held = &sites.clax.get().unwrap().drafts;
    assert_eq!(held.held(&aid, &drafted[0].0, &drafted[0].1), Some(false));
    let handing = sites.handing.get().unwrap();
    let url = format!("/_clax/draft/{}/{}/", drafted[0].0, drafted[0].1);
    let (s, b) = on_clax(&site, &clax, &aid, "GET", &url, &cookie, None).await;
    assert_eq!(s, 200);
    assert!(String::from_utf8_lossy(&b).contains("aaaa"));
    assert_eq!(
        handing.handed.lock().unwrap().as_slice(),
        [format!("GET {url}")]
    );
    let url = format!("/_clax/draft/{}/{}/", drafted[1].0, drafted[1].1);
    let (s, b) = on_clax(&site, &clax, &aid, "GET", &url, &cookie, None).await;
    assert_eq!(s, 200);
    assert!(String::from_utf8_lossy(&b).contains("bbbb"));
    assert_eq!(
        handing.handed.lock().unwrap().len(),
        1,
        "a held one is the clax's own"
    );
}

/// A revision the clax's server does not hold yet is handed to the
/// instance, which serves it; a draft the instance ended while its send to
/// the clax fails is served there until the instance's send goes through
/// (it is left due: the instance's alarm sends it again) or, at most,
/// until it goes idle by its revision time, DRAFT_IDLE_SECS after it; then
/// it is the instance's to answer, 404.
#[tokio::test]
async fn a_draft_the_clax_does_not_hold_is_the_instance_s_to_answer() {
    let (site, sites, clax, sync) = served_elsewhere().await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let sid = site.ts.register_session("claude", "h1").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let first = draft_as(&site, &owner, &sid, &aid, "<p>first</p>").await;
    sync.flush(&site.ts.state).await;
    let (s, src) = site.code(&owner, &aid, json!({"partitioned": true})).await;
    assert_eq!(s, 200);
    let cookie = redeem_on(&site, &clax, &aid, &src)
        .await
        .expect("it redeems");
    let handing = sites.handing.get().unwrap();
    let url = |d: &(String, String)| format!("/_clax/draft/{}/{}/", d.0, d.1);
    let (s, _) = on_clax(&site, &clax, &aid, "GET", &url(&first), &cookie, None).await;
    assert_eq!(s, 200);
    assert!(
        handing.handed.lock().unwrap().is_empty(),
        "held: the clax's own"
    );
    // A revision whose send has not arrived: the instance serves it.
    let second = draft_as(&site, &owner, &sid, &aid, "<p>second</p>").await;
    let (s, b) = on_clax(&site, &clax, &aid, "GET", &url(&second), &cookie, None).await;
    assert_eq!(s, 200);
    assert!(String::from_utf8_lossy(&b).contains("second"));
    assert_eq!(
        handing.handed.lock().unwrap().as_slice(),
        [format!("GET {}", url(&second))]
    );
    sync.flush(&site.ts.state).await;
    let (s, _) = on_clax(&site, &clax, &aid, "GET", &url(&second), &cookie, None).await;
    assert_eq!(s, 200);
    assert_eq!(handing.handed.lock().unwrap().len(), 1, "now held");
    // Ended at the instance while its send fails: still served here.
    sites
        .drafts_failing
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let r = site
        .ts
        .authed(
            site.ts
                .client
                .delete(format!("{}/api/sessions/{sid}/drafts/{aid}", site.ts.base)),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    sync.flush(&site.ts.state).await;
    assert!(sync.behind(), "the failed send is left due");
    site.clock.advance(clax_core::drafts::DRAFT_IDLE_SECS - 1);
    let (s, _) = on_clax(&site, &clax, &aid, "GET", &url(&second), &cookie, None).await;
    assert_eq!(s, 200, "until it goes idle by its revision time");
    site.clock.advance(1);
    let (s, _) = on_clax(&site, &clax, &aid, "GET", &url(&second), &cookie, None).await;
    assert_eq!(s, 404, "idle: the instance's to answer");
    assert_eq!(handing.handed.lock().unwrap().len(), 2);
    // The send goes through at the next flush: nothing left due.
    sites
        .drafts_failing
        .store(false, std::sync::atomic::Ordering::SeqCst);
    sync.flush(&site.ts.state).await;
    assert!(!sync.behind());
}

/// A clax's server asks the instance for its live drafts once however many
/// draft requests come at once, and for none whose token has no draft
/// token's form or whose caller its site's access check refused.
#[tokio::test]
async fn draft_pulls_are_one_for_many_and_none_for_a_bad_token_or_a_caller_refused() {
    let (site, sites, clax, _sync) = served_elsewhere().await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let sid = site.ts.register_session("claude", "h1").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let d = draft_as(&site, &owner, &sid, &aid, "<p>drafted</p>").await;
    let handing = sites.handing.get().unwrap();
    let asked = || {
        handing
            .drafts_asked
            .load(std::sync::atomic::Ordering::SeqCst)
    };
    // The site's copy, by a site code, and nothing of the drafts yet.
    let (s, src) = site.code(&owner, &aid, json!({"partitioned": true})).await;
    assert_eq!(s, 200);
    let cookie = redeem_on(&site, &clax, &aid, &src)
        .await
        .expect("it redeems");
    let url = format!("/_clax/draft/{}/{}/", d.0, d.1);
    let (s, _) = on_clax(&site, &clax, &aid, "GET", &url, "", None).await;
    assert_eq!(s, 401, "no session: refused");
    let bad = format!("/_clax/draft/{}/not-a-token/", d.0);
    let (s, _) = on_clax(&site, &clax, &aid, "GET", &bad, &cookie, None).await;
    assert_eq!(s, 404);
    assert_eq!(asked(), 0, "no ask for either");
    let (a, b, c) = tokio::join!(
        on_clax(&site, &clax, &aid, "GET", &url, &cookie, None),
        on_clax(&site, &clax, &aid, "GET", &url, &cookie, None),
        on_clax(&site, &clax, &aid, "GET", &url, &cookie, None)
    );
    assert_eq!((a.0, b.0, c.0), (200, 200, 200));
    assert_eq!(asked(), 1, "one ask for three");
    assert!(handing.handed.lock().unwrap().is_empty());
}

/// A visitor's read of the artifact that a clax on the previous release
/// hands over is answered by the instance as the clax now answers it.
#[tokio::test]
async fn the_instance_answers_a_visitor_s_artifact_read_handed_by_the_previous_release() {
    let (site, sites, clax, sync) = served_elsewhere().await;
    let _owner = site.owner().await;
    let aid = site.artifact("Open plan").await;
    let id = clax_core::ArtifactId::parse(&aid).unwrap();
    open_to_world(&site, &aid).await;
    sync.flush(&site.ts.state).await;
    let handing = sites.handing.get().unwrap();
    let visitor = clax_http::site_access::SiteCaller::Visitor("v_0123456789abcdef012345".into());
    let req = axum::http::Request::get("/_clax/api/artifact")
        .header("host", site.site_host(&aid))
        .body(axum::body::Body::empty())
        .unwrap();
    let there =
        clax_server::routes::site::serve_handed(&handing.router, &site.ts.state, &id, visitor, req)
            .await;
    assert_eq!(there.status(), 200);
    let there: Value = serde_json::from_slice(
        &axum::body::to_bytes(there.into_body(), 1 << 20)
            .await
            .unwrap(),
    )
    .unwrap();
    use tower::ServiceExt as _;
    let host = site.site_host(&aid);
    let here = clax
        .clone()
        .oneshot(
            axum::http::Request::get("/_clax/api/artifact")
                .header("host", &host)
                .header("origin", format!("http://{host}"))
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(here.status(), 200);
    let here: Value = serde_json::from_slice(
        &axum::body::to_bytes(here.into_body(), 1 << 20)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(there["artifact"]["id"], here["artifact"]["id"]);
    assert_eq!(there["artifact"]["title"], here["artifact"]["title"]);
}

/// A clax's events wait while its copy is still due: a version relayed to
/// a clax's server whose copy of that version failed would have its tabs
/// refetch rows without it. They go after the copy, in the flush that
/// delivered it.
#[tokio::test]
async fn a_claxs_events_wait_for_its_copy_that_failed() {
    use std::sync::atomic::Ordering;
    let (site, sites, _clax, sync) = served_elsewhere_with(true).await;
    let aid = site.artifact("Plan").await;
    sync.flush(&site.ts.state).await;
    let relayed = || sites.relayed.lock().unwrap().len();
    let copies = || sites.sent.lock().unwrap().len();
    let (r0, c0) = (relayed(), copies());
    sites.failing.store(1, Ordering::SeqCst);
    let r = site
        .ts
        .authed(
            site.ts
                .client
                .post(format!("{}/api/artifacts/{aid}/versions", site.ts.base)),
        )
        .json(&json!({"if_version": 1, "files": {
            "index.html": {"content": "<h1>v2</h1>", "encoding": "utf8"},
        }}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 201);
    sync.flush(&site.ts.state).await;
    assert_eq!(copies(), c0, "the copy failed");
    assert_eq!(relayed(), r0, "its events wait for it");
    assert!(sync.behind(), "the host comes back for both");
    sync.flush(&site.ts.state).await;
    assert_eq!(copies(), c0 + 1, "the copy went");
    assert_eq!(relayed(), r0 + 1, "then its events");
    let batch = sites.relayed.lock().unwrap().last().cloned().unwrap();
    assert!(
        serde_json::to_string(&batch).unwrap().contains("version"),
        "{batch:?}"
    );
    assert!(!sync.behind(), "{:?}", sync.behind_by());
}

/// A deleted clax's queued events, its deletion among them, reach its
/// server before the server is erased; nothing is relayed to it after.
#[tokio::test]
async fn a_claxs_deletion_is_relayed_before_its_server_is_erased() {
    let (site, sites, _clax, sync) = served_elsewhere_with(true).await;
    let aid = site.artifact("Doomed").await;
    sync.flush(&site.ts.state).await;
    sites.calls.lock().unwrap().clear();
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
    let calls: Vec<&str> = sites
        .calls
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, a)| *a == aid)
        .map(|(c, _)| *c)
        .collect();
    assert_eq!(calls, ["relay", "erase"]);
    let batch = sites.relayed.lock().unwrap().last().cloned().unwrap();
    assert!(
        serde_json::to_string(&batch)
            .unwrap()
            .contains("artifact_deleted"),
        "{batch:?}"
    );
    assert!(!sync.behind(), "{:?}", sync.behind_by());
}

/// A write the instance takes (a comment) asks the clax's server, which
/// holds the artifact's live seats, whether the writer may: while it does
/// not answer the write is refused 503, never let through on the
/// instance's seats, which hold none of the clax's.
#[tokio::test]
async fn a_write_is_refused_while_the_server_that_holds_the_seats_does_not_answer() {
    let (site, sites, _clax, sync) = served_elsewhere_with(true).await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let (sam, sam_pid) = site.member(&owner, "Sam").await;
    let (s, v) = site
        .send(
            &owner,
            reqwest::Method::PUT,
            &format!("/api/hosted/artifacts/{aid}/shares"),
            json!({"person": sam_pid, "access": "commenter"}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    sync.flush(&site.ts.state).await;
    let comment = |body: &'static str| {
        let (site, sam, aid) = (&site, &sam, aid.clone());
        async move {
            let form = reqwest::multipart::Form::new()
                .text("anchor", clax_testkit::element_anchor().to_string())
                .text("body", body)
                .text("version", "1");
            let r = site
                .public(
                    sam,
                    reqwest::Method::POST,
                    &format!("/api/artifacts/{aid}/threads"),
                )
                .multipart(form)
                .send()
                .await
                .unwrap();
            let status = r.status().as_u16();
            (status, r.json::<Value>().await.unwrap_or(Value::Null))
        }
    };
    sites
        .silent_seats
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let (s, v) = comment("while it is silent").await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (503, Some("seats_unavailable")),
        "{v}"
    );
    sites
        .silent_seats
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let (s, v) = comment("once it answers").await;
    assert_eq!(s, 201, "{v}");
}

/// A ticket for `b`'s session, from the instance (`POST
/// /api/hosted/ticket`), as the shell asks for one before it calls a
/// clax's own server.
async fn ticket_for(site: &Site, b: &Browser) -> String {
    let (s, v) = site
        .send(b, reqwest::Method::POST, "/api/hosted/ticket", json!({}))
        .await;
    assert_eq!(s, 200, "{v}");
    v["ticket"].as_str().unwrap().to_string()
}

/// A request on the public host to a clax's own server `router`, as the
/// shell sends it: its ticket in `x-clax-ticket` (none with `None`) and
/// the shell's `Origin`.
fn clax_request(
    site: &Site,
    method: &str,
    path: &str,
    ticket: Option<&str>,
) -> axum::http::request::Builder {
    let mut req = axum::http::Request::builder()
        .method(method)
        .uri(path)
        .header("host", site.public_host())
        .header("origin", &site.origin);
    if let Some(t) = ticket {
        req = req.header(clax_http::shell_gate::TICKET_HEADER, t);
    }
    req.extension(axum::extract::ConnectInfo(clax_http::auth::Conn {
        peer: std::net::SocketAddr::from(([203, 0, 113, 9], 50_000)),
        local: site.ts.addr,
    }))
}

/// `method path` on a clax's own server `router` with `ticket`
/// ([`clax_request`]) and `body` as JSON (none for `Value::Null`): the
/// status and the JSON answered.
async fn app_send(
    site: &Site,
    router: &axum::Router,
    method: &str,
    path: &str,
    ticket: Option<&str>,
    body: Value,
) -> (u16, Value) {
    use tower::ServiceExt as _;
    let req = clax_request(site, method, path, ticket);
    let req = if body.is_null() {
        req.body(axum::body::Body::empty())
    } else {
        req.header("content-type", "application/json")
            .body(axum::body::Body::from(body.to_string()))
    }
    .unwrap();
    let res = router.clone().oneshot(req).await.unwrap();
    let status = res.status().as_u16();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// The status of a `GET` of `path` on `router` with `ticket`, its body
/// left unread (a stream's never ends).
async fn app_status(site: &Site, router: &axum::Router, path: &str, ticket: Option<&str>) -> u16 {
    use tower::ServiceExt as _;
    let req = clax_request(site, "GET", path, ticket)
        .body(axum::body::Body::empty())
        .unwrap();
    router.clone().oneshot(req).await.unwrap().status().as_u16()
}

/// The public IDs a presence answer lists.
fn listed(v: &Value) -> Vec<String> {
    let mut out: Vec<String> = v["people"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["public_id"].as_str().unwrap().to_string())
        .collect();
    out.sort();
    out
}

/// A clax's own stream on its own server (`GET /api/artifacts/<ID>/stream`
/// natively): its `ready`, and the next SSE block, as text.
struct ClaxStream {
    id: String,
    body: axum::body::BodyDataStream,
    /// What was read past the last block.
    buf: String,
}

impl ClaxStream {
    async fn open(site: &Site, router: &axum::Router, aid: &str, ticket: &str) -> ClaxStream {
        use tower::ServiceExt as _;
        let req = clax_request(
            site,
            "GET",
            &format!("/api/artifacts/{aid}/stream"),
            Some(ticket),
        )
        .body(axum::body::Body::empty())
        .unwrap();
        let res = router.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), 200);
        let mut body = res.into_body().into_data_stream();
        let ready = clax_testkit::within("ready", body.next())
            .await
            .unwrap()
            .unwrap();
        let ready = String::from_utf8(ready.to_vec()).unwrap();
        assert!(ready.starts_with("event: ready\n"), "{ready}");
        assert!(
            !ready.contains("clax_stream"),
            "a clax's own names none: {ready}"
        );
        let data: Value = serde_json::from_str(
            ready
                .lines()
                .nth(1)
                .unwrap()
                .strip_prefix("data: ")
                .unwrap(),
        )
        .unwrap();
        ClaxStream {
            id: data["stream"].as_str().unwrap().to_string(),
            body,
            buf: String::new(),
        }
    }

    /// The next event block: its event's name and data (an `id:` line, a
    /// keep-alive, and chunk edges aside).
    async fn next(&mut self) -> (String, Value) {
        loop {
            if let Some(at) = self.buf.find("\n\n") {
                let block: String = self.buf.drain(..at + 2).collect();
                let field = |k: &str| {
                    block
                        .lines()
                        .find_map(|l| l.strip_prefix(k))
                        .map(str::to_string)
                };
                if let (Some(name), Some(data)) = (field("event: "), field("data: ")) {
                    return (name, serde_json::from_str(&data).unwrap());
                }
                continue;
            }
            let b = clax_testkit::within("the next block", self.body.next())
                .await
                .unwrap()
                .unwrap();
            self.buf.push_str(std::str::from_utf8(&b).unwrap());
        }
    }
}

/// A clax's presence is reported and read on its own server (its shell
/// object on the Worker) through the artifact's own presence route, each
/// browser by its ticket: the instance's registry holds none of it, and
/// after each session's first pass no report or read calls the instance.
#[tokio::test]
async fn a_claxs_presence_is_reported_and_read_on_its_own_server_alone() {
    let (site, sites, clax, sync) = served_elsewhere_with(true).await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let (sam, sam_pid) = site.member(&owner, "Sam").await;
    site.share(&owner, &aid, &sam_pid).await;
    sync.flush(&site.ts.state).await;
    let (sam_t, owner_t) = (
        ticket_for(&site, &sam).await,
        ticket_for(&site, &owner).await,
    );
    let calls = || {
        sites
            .handing
            .get()
            .unwrap()
            .first_passes
            .load(std::sync::atomic::Ordering::SeqCst)
    };
    let path = format!("/api/artifacts/{aid}/presence");
    let (s, v) = app_send(
        &site,
        &clax,
        "PUT",
        &path,
        Some(&sam_t),
        json!({"state": "here", "tab": "t1"}),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(listed(&v), std::slice::from_ref(&sam_pid));
    let (s, v) = app_send(
        &site,
        &clax,
        "PUT",
        &path,
        Some(&owner_t),
        json!({"state": "away", "tab": "t2"}),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(listed(&v).len(), 2, "{v}");
    let first = calls();
    assert!(first <= 2, "one first pass a session at most: {first}");
    // Heartbeats and reads after that never call the instance.
    for _ in 0..3 {
        let (s, _) = app_send(
            &site,
            &clax,
            "PUT",
            &path,
            Some(&sam_t),
            json!({"state": "here", "tab": "t1"}),
        )
        .await;
        assert_eq!(s, 200);
    }
    let (s, v) = app_send(&site, &clax, "GET", &path, Some(&sam_t), Value::Null).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(listed(&v).len(), 2, "{v}");
    assert_eq!(calls(), first);
    assert!(
        site.ts.state.presence.for_artifact(&aid).is_empty(),
        "the instance holds none of it"
    );
    // A body naming another artifact is refused.
    let (s, v) = app_send(
        &site,
        &clax,
        "PUT",
        &path,
        Some(&sam_t),
        json!({"state": "here", "artifact_id": "8r4m0nzy3c5v"}),
    )
    .await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (400, Some("invalid_args"))
    );
    // No ticket, no report.
    let (s, _) = app_send(
        &site,
        &clax,
        "PUT",
        &path,
        None,
        json!({"state": "here", "tab": "t1"}),
    )
    .await;
    assert_eq!(s, 401);
}

/// A clax's own stream opens only for who reads the clax, a guest as a
/// person; a share added later lets the person in.
#[tokio::test]
async fn a_claxs_own_stream_needs_reading_it() {
    let (site, _sites, clax, sync) = served_elsewhere_with(true).await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let (sam, sam_pid) = site.member(&owner, "Sam").await;
    // A guest, named on a page of the instance's: the clax is not shared
    // by link.
    let r = site
        .public(&Browser::default(), reqwest::Method::PUT, "/api/viewers/me")
        .json(&json!({"display_name": "Gil"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let gil = Browser {
        cookie: Some(
            r.headers()[SET_COOKIE]
                .to_str()
                .unwrap()
                .strip_prefix("clax_session=")
                .unwrap()
                .split(';')
                .next()
                .unwrap()
                .to_string(),
        ),
    };
    sync.flush(&site.ts.state).await;
    let path = format!("/api/artifacts/{aid}/stream");
    for (who, b) in [("Sam", &sam), ("Gil", &gil)] {
        let t = ticket_for(&site, b).await;
        let s = app_status(&site, &clax, &path, Some(&t)).await;
        assert!(matches!(s, 401 | 403 | 404), "{who}: {s}");
        let sub = format!("{path}/abc");
        let (s, _) = app_send(
            &site,
            &clax,
            "POST",
            &sub,
            Some(&t),
            json!({"subscribe": [format!("artifact:{aid}")]}),
        )
        .await;
        assert!(matches!(s, 401 | 403 | 404), "{who} subscribing: {s}");
    }
    // Shared now: Sam reads it there.
    site.share(&owner, &aid, &sam_pid).await;
    sync.flush(&site.ts.state).await;
    let t = ticket_for(&site, &sam).await;
    assert_eq!(app_status(&site, &clax, &path, Some(&t)).await, 200);
}

/// The instance's events of a clax reach the streams of its own server in
/// the order the instance published them, a batch at a time with the
/// copies; a batch that did not reach it goes again, first; the
/// instance's server built anew goes on with the clax's numbering; and a
/// server that missed some (a batch lost with the server that queued it)
/// tells every stream to refetch. Its own stream takes its own topics alone.
#[tokio::test]
async fn the_instances_events_of_a_clax_reach_its_own_streams_in_order() {
    let (site, sites, clax, sync) = served_elsewhere_with(true).await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let other = site.artifact("Other").await;
    sync.flush(&site.ts.state).await;
    let t = ticket_for(&site, &owner).await;
    let mut stream = ClaxStream::open(&site, &clax, &aid, &t).await;
    let sub = format!("/api/artifacts/{aid}/stream/{}", stream.id);
    for refused in [
        json!({"subscribe": ["gallery"]}),
        json!({"subscribe": [format!("artifact:{other}")]}),
        json!({"subscribe": [format!("docs:{aid}?reader={other}")]}),
        json!({"unsubscribe": ["inbox"]}),
    ] {
        let (s, v) = app_send(&site, &clax, "POST", &sub, Some(&t), refused.clone()).await;
        assert_eq!(
            (s, v["error"]["code"].as_str()),
            (400, Some("invalid_topic")),
            "{refused}"
        );
    }
    let (s, v) = app_send(
        &site,
        &clax,
        "POST",
        &sub,
        Some(&t),
        json!({"subscribe": [format!("artifact:{aid}"), format!("working:{aid}")]}),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let publish = |n: u32| {
        let (site, aid) = (&site, aid.clone());
        async move {
            let r = site
                .ts
                .authed(
                    site.ts
                        .client
                        .post(format!("{}/api/artifacts/{aid}/versions", site.ts.base)),
                )
                .json(&json!({"if_version": n - 1, "files": {
                    "index.html": {"content": format!("<h1>v{n}</h1>"), "encoding": "utf8"},
                }}))
                .send()
                .await
                .unwrap();
            assert_eq!(r.status(), 201);
        }
    };
    publish(2).await;
    sync.flush(&site.ts.state).await;
    let (name, data) = stream.next().await;
    assert_eq!(
        (name.as_str(), data["n"].as_u64()),
        ("version", Some(2)),
        "{data}"
    );
    // The clax's server is unreachable: the batch waits, and goes first.
    sites
        .refuse_relays
        .store(true, std::sync::atomic::Ordering::SeqCst);
    publish(3).await;
    sync.flush(&site.ts.state).await;
    assert!(sync.behind(), "the host comes back for it");
    sites
        .refuse_relays
        .store(false, std::sync::atomic::Ordering::SeqCst);
    publish(4).await;
    sync.flush(&site.ts.state).await;
    assert!(!sync.behind(), "{:?}", sync.behind_by());
    for n in [3, 4] {
        let (name, data) = stream.next().await;
        assert_eq!(
            (name.as_str(), data["n"].as_u64()),
            ("version", Some(n)),
            "{data}"
        );
    }
    let last = sites.relayed.lock().unwrap().last().cloned().unwrap();
    assert_eq!(
        (last.from, last.events.len()),
        (3, 2),
        "versions 3 and 4 in one batch, after 1 and 2"
    );
    // An agent's working record, made at the instance, reaches the clax's
    // `working` topic the same way.
    site.ts.state.events.publish(clax_core::Event::Working {
        artifact_id: aid.clone(),
        working: vec![],
    });
    sync.flush(&site.ts.state).await;
    let (name, data) = stream.next().await;
    assert_eq!(
        (name.as_str(), data["topic"].as_str()),
        ("working", Some(format!("working:{aid}").as_str())),
        "{data}"
    );
    // The instance's server built anew over the same storage (a wake):
    // it goes on with the clax's numbering, so its first batch is no gap
    // and no topic is refetched.
    let fresh = clax_http::site_host::SiteSync::new(&site.ts.state);
    publish(5).await;
    fresh.flush(&site.ts.state).await;
    let (name, data) = stream.next().await;
    assert_eq!(
        (name.as_str(), data["n"].as_u64()),
        ("version", Some(5)),
        "{data}"
    );
    // A batch queued and lost with its server (never sent): the next
    // server's first batch is a gap, and each topic is refetched before
    // its event.
    sites
        .refuse_relays
        .store(true, std::sync::atomic::Ordering::SeqCst);
    publish(6).await;
    fresh.flush(&site.ts.state).await;
    drop(fresh);
    sites
        .refuse_relays
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let third = clax_http::site_host::SiteSync::new(&site.ts.state);
    publish(7).await;
    third.flush(&site.ts.state).await;
    let mut resynced = Vec::new();
    for _ in 0..2 {
        let (name, data) = stream.next().await;
        assert_eq!(
            (name.as_str(), data["reason"].as_str()),
            ("resync", Some("gap")),
            "{data}"
        );
        resynced.push(data["topic"].as_str().unwrap().to_string());
    }
    resynced.sort();
    assert_eq!(
        resynced,
        [format!("artifact:{aid}"), format!("working:{aid}")]
    );
    let (name, data) = stream.next().await;
    assert_eq!(
        (name.as_str(), data["n"].as_u64()),
        ("version", Some(7)),
        "{data}"
    );
}

/// A clax deleted while a viewer holds its own stream: the viewer hears of
/// the deletion there, before the clax's server is erased (which then
/// takes nothing in).
#[tokio::test]
async fn a_claxs_deletion_reaches_its_own_streams_before_its_server_is_erased() {
    let (site, sites, clax, sync) = served_elsewhere_with(true).await;
    let owner = site.owner().await;
    let aid = site.artifact("Doomed").await;
    sync.flush(&site.ts.state).await;
    let t = ticket_for(&site, &owner).await;
    let mut stream = ClaxStream::open(&site, &clax, &aid, &t).await;
    let sub = format!("/api/artifacts/{aid}/stream/{}", stream.id);
    let (s, v) = app_send(
        &site,
        &clax,
        "POST",
        &sub,
        Some(&t),
        json!({"subscribe": [format!("artifact:{aid}")]}),
    )
    .await;
    assert_eq!(s, 200, "{v}");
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
    assert_eq!(*sites.erased.lock().unwrap(), std::slice::from_ref(&aid));
    let (name, data) = stream.next().await;
    assert_eq!(
        (name.as_str(), data["topic"].as_str()),
        ("artifact_deleted", Some(format!("artifact:{aid}").as_str())),
        "{data}"
    );
}

/// The owner renamed while they are listed on a clax's presence, kept by
/// its own server (on a hosted Clax the owner's and a guest's `PUT
/// /api/viewers/me` rename them): the instance sends that server their
/// rows where they were admitted, and the clax's presence, and the
/// `presence` event its own stream carries, show the new name at once, as
/// a rename on one server does.
#[tokio::test]
async fn a_rename_reaches_a_claxs_own_presence_at_once() {
    let (site, _sites, clax, sync) = served_elsewhere_with(true).await;
    let owner = site.owner().await;
    let aid = site.artifact("Plan").await;
    let (sam, sam_pid) = site.member(&owner, "Sam").await;
    site.share(&owner, &aid, &sam_pid).await;
    sync.flush(&site.ts.state).await;
    let (sam_t, owner_t) = (
        ticket_for(&site, &sam).await,
        ticket_for(&site, &owner).await,
    );
    let mut stream = ClaxStream::open(&site, &clax, &aid, &sam_t).await;
    let (s, v) = app_send(
        &site,
        &clax,
        "POST",
        &format!("/api/artifacts/{aid}/stream/{}", stream.id),
        Some(&sam_t),
        json!({"subscribe": [format!("presence:{aid}")]}),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let presence = format!("/api/artifacts/{aid}/presence");
    let (s, v) = app_send(
        &site,
        &clax,
        "PUT",
        &presence,
        Some(&owner_t),
        json!({"state": "here", "tab": "o1"}),
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let owner_pid = site.ts.store.owner_public_id().unwrap().unwrap();
    let name_of = |v: &Value| {
        v["people"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["public_id"] == owner_pid.as_str())
            .map(|p| p["display_name"].as_str().unwrap_or("").to_string())
    };
    let before = name_of(&v).expect("the owner is listed");
    assert_ne!(before, "Samuel");
    loop {
        let (name, data) = stream.next().await;
        if name == "presence" && name_of(&data).is_some() {
            break;
        }
    }
    let (s, v) = site
        .send(
            &owner,
            reqwest::Method::PUT,
            "/api/viewers/me",
            json!({"display_name": "Samuel"}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    sync.flush(&site.ts.state).await;
    let (s, v) = app_send(&site, &clax, "GET", &presence, Some(&sam_t), Value::Null).await;
    assert_eq!((s, name_of(&v).as_deref()), (200, Some("Samuel")), "{v}");
    let (name, data) = stream.next().await;
    assert_eq!(
        (name.as_str(), name_of(&data).as_deref()),
        ("presence", Some("Samuel")),
        "{data}"
    );
}
