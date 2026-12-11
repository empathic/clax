//! A hosted test daemon's people as the server's tests of packs on a hosted
//! Clax use them: its owner (the instance's admin, signed in through
//! setup), the people the owner invites, each in a browser of their own;
//! the pages each makes; and the site sessions their browsers open on a
//! page's site.

use super::TestServer;
use crate::remotes::{SECRET, json_of};
use clax_core::working::ManualClock;
use clax_http::state::AppState;
use reqwest::Method;
use reqwest::header::{COOKIE, HOST, ORIGIN, SET_COOKIE};
use serde_json::{Value, json};
use std::sync::Arc;

/// The handshake state a browser of [`Hosted`] holds when it opens a site
/// session.
const STATE: &str = "hosted-testkit-state";

/// A hosted daemon on a stopped clock.
pub struct Hosted {
    pub ts: TestServer,
    pub clock: Arc<ManualClock>,
    origin: String,
}

/// One person's browser: their clax.dev session, and their public ID.
#[derive(Clone, Debug)]
pub struct Browser {
    pub cookie: String,
    pub pid: String,
}

/// The session cookie a sign-in's answer `res` sets.
fn session_of(res: &reqwest::Response) -> String {
    res.headers()[SET_COOKIE]
        .to_str()
        .unwrap()
        .strip_prefix("clax_session=")
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string()
}

impl Hosted {
    /// A hosted daemon on a clock stopped at `at`, `f` changing its state
    /// once it is hosted (installing a driver, say), whose ClaxBot may reach
    /// a scripted model on a loopback port.
    pub async fn new(at: &str, f: impl FnOnce(&mut AppState)) -> Hosted {
        let clock = Arc::new(ManualClock::at(at));
        // Its scripted model listens on a loopback port.
        let ts = TestServer::spawn_hosted_with(clock.clone(), Some(SECRET), |s| {
            s.store.set_base_url_policy(
                clax_store::bot_settings::BaseUrlPolicy::HostedLoopbackForTests,
            );
            f(s);
        })
        .await;
        let origin = format!("http://localhost:{}", ts.addr.port());
        Hosted { ts, clock, origin }
    }

    fn public_host(&self) -> String {
        format!("localhost:{}", self.ts.addr.port())
    }

    /// A sign-in at `path` from a new browser: that browser.
    async fn signed_in(&self, path: &str, body: Value) -> Browser {
        let res = self
            .ts
            .client
            .post(format!("{}{path}", self.ts.base))
            .header(HOST, self.public_host())
            .header(ORIGIN, &self.origin)
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 200, "{path}");
        let mut b = Browser {
            cookie: session_of(&res),
            pid: String::new(),
        };
        let (_, me) = self.api(&b, Method::GET, "/api/hosted/me", None).await;
        b.pid = me["person"]["public_id"].as_str().unwrap().to_string();
        b
    }

    /// The owner, Ada, signed in through setup: the instance's admin.
    pub async fn owner(&self) -> Browser {
        self.signed_in(
            "/api/hosted/setup",
            json!({"secret": SECRET, "name": "Ada"}),
        )
        .await
    }

    /// A person `owner` invites with `rights` (none: the default, their own
    /// space alone), joined in a new browser.
    pub async fn person(&self, owner: &Browser, name: &str, rights: Option<Value>) -> Browser {
        let mut body = json!({"name": name});
        if let Some(r) = rights {
            body["rights"] = r;
        }
        let (s, v) = self
            .api(owner, Method::POST, "/api/people/invites", Some(body))
            .await;
        assert_eq!(s, 201, "{v}");
        let code = v["invite"]["url"]
            .as_str()
            .unwrap()
            .rsplit('/')
            .next()
            .unwrap()
            .to_string();
        self.signed_in(&format!("/api/hosted/invites/{code}/accept"), json!({}))
            .await
    }

    /// Lets ClaxBot run for `b`, as `admin` does from People
    /// (`PUT /api/admin/people/<ID>/flags`).
    pub async fn claxbot_for(&self, admin: &Browser, b: &Browser) {
        let (s, v) = self
            .api(
                admin,
                Method::PUT,
                &format!("/api/admin/people/{}/flags", b.pid),
                Some(json!({"claxbot": true})),
            )
            .await;
        assert_eq!(s, 200, "{v}");
    }

    /// A request of `b`'s browser at the public origin, as the shell makes
    /// it.
    pub fn req(&self, b: &Browser, method: Method, path: &str) -> reqwest::RequestBuilder {
        let mut r = self
            .ts
            .client
            .request(method.clone(), format!("{}{path}", self.ts.base))
            .header(HOST, self.public_host())
            .header(COOKIE, format!("clax_session={}", b.cookie));
        if method != Method::GET {
            r = r.header(ORIGIN, &self.origin);
        }
        r
    }

    /// [`Hosted::req`] with `body`, sent: the status and the answer.
    pub async fn api(
        &self,
        b: &Browser,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> (u16, Value) {
        let mut r = self.req(b, method, path);
        if let Some(body) = body {
            r = r.json(&body);
        }
        json_of(r.send().await.unwrap()).await
    }

    /// An artifact titled `title` of `files` (`{path: {content}}`) that
    /// `maker` made (published as their agent publishes it), through the
    /// store and its version check: the store's answer.
    ///
    /// # Errors
    /// The store's refusal of the version.
    pub async fn made_by(
        &self,
        maker: &Browser,
        title: &str,
        files: Value,
    ) -> clax_core::Result<String> {
        let req: clax_core::publish::PublishRequest =
            serde_json::from_value(json!({"title": title, "files": files})).unwrap();
        let mut p = clax_core::publish::validate(req).unwrap();
        p.person = Some(maker.pid.clone());
        let (a, _) = self
            .ts
            .store
            .create_artifact_async(&clax_core::audit::AuditCtx::DAEMON, p, None)
            .await?;
        Ok(a.id)
    }

    /// Shares `aid` with `with` at `access`, as `maker`'s browser does.
    pub async fn share(&self, maker: &Browser, aid: &str, with: &Browser, access: &str) {
        let (s, v) = self
            .api(
                maker,
                Method::PUT,
                &format!("/api/hosted/artifacts/{aid}/shares"),
                Some(json!({"person": with.pid, "access": access})),
            )
            .await;
        assert_eq!(s, 200, "{v}");
    }

    /// The `Cookie` header of a site session `b` opens on `aid`'s site, as
    /// the shell opens one; `None` when they may not open one.
    pub async fn site_cookie(&self, b: &Browser, aid: &str) -> Option<String> {
        let (s, v) = self
            .api(
                b,
                Method::POST,
                &format!("/api/artifacts/{aid}/site-code"),
                Some(json!({"next": "/", "state": STATE})),
            )
            .await;
        if s != 200 {
            return None;
        }
        Some(
            self.ts
                .redeem_site_code(v["src"].as_str().unwrap(), STATE)
                .await,
        )
    }

    /// A site API request (`/_clax/api/<path>`) on `aid`'s site from its own
    /// origin, as the page whose site session is `cookie` makes it.
    pub async fn site(
        &self,
        aid: &str,
        cookie: &str,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> (u16, Value) {
        let host = self.ts.site_host(aid);
        let mut r = self
            .ts
            .client
            .request(method, format!("{}/_clax/api/{path}", self.ts.base))
            .header(HOST, &host)
            .header(ORIGIN, format!("http://{host}"))
            .header(COOKIE, cookie);
        if let Some(b) = body {
            r = r.json(&b);
        }
        let res = r.send().await.unwrap();
        let s = res.status().as_u16();
        (s, res.json().await.unwrap_or(Value::Null))
    }
}
