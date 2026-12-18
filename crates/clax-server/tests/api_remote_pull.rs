//! Pulling a page from a connected Clax (`clax_server::pull`): a watch of
//! a page the signed-in person may edit there brings it here, linked, and
//! its new versions go up there on their own.

use clax_core::working::ManualClock;
use clax_server::linked::{BACKSTOP, Linked};
use clax_testkit::remotes::{PAGE, Public, connect, enc, json_of, local_req};
use clax_testkit::{ManualSleeper, TestServer, until};
use reqwest::Method;
use serde_json::{Value, json};
use std::sync::Arc;

/// A local daemon signed in to a hosted one as its owner, whose page
/// `raid` an agent of the local daemon watches, and so pulls.
struct Pulled {
    public: Public,
    local: TestServer,
    sleeper: Arc<ManualSleeper>,
    raid: String,
    url: String,
    sid: String,
    /// The local artifact the page became.
    aid: String,
}

impl Pulled {
    async fn new() -> Pulled {
        let public = Public::new().await;
        let sleeper = Arc::new(ManualSleeper::default());
        let clock = Arc::new(ManualClock::at("2026-10-12T10:00:00Z"));
        let sl = sleeper.clone();
        let local = TestServer::spawn_with_clock_and(clock, move |s| {
            s.linked = Arc::new(Linked::new(sl));
        })
        .await;
        let remote = connect(&local, &public).await;
        let raid = public.publish().await;
        let url = format!("{}/a/{raid}", public.origin);
        let sid = local.register_session("claude", "h-editor").await["id"]
            .as_str()
            .unwrap()
            .to_string();
        let (s, v) = local_req(
            &local,
            Method::PATCH,
            &format!("/api/sessions/{sid}"),
            json!({"name": "editor"}),
            None,
        )
        .await;
        assert_eq!(s, 200, "{v}");
        let (s, w) = local_req(
            &local,
            Method::PUT,
            &format!("/api/sessions/{sid}/remote-watches"),
            json!({"remote": remote["id"], "artifact_id": raid, "url": url}),
            Some(&sid),
        )
        .await;
        assert_eq!(s, 200, "{w}");
        assert_eq!(w["pulled"]["version"], 1, "{w}");
        assert_eq!(w["pulled"]["remote_version"], 1, "{w}");
        assert!(w.get("mirror").is_none(), "{w}");
        assert_eq!(w["watch"]["replies_armed"], true, "{w}");
        let aid = w["pulled"]["artifact_id"].as_str().unwrap().to_string();
        Pulled {
            public,
            local,
            sleeper,
            raid,
            url,
            sid,
            aid,
        }
    }

    /// The agent's publish of `body` on local version `on`.
    async fn publish(&self, body: &str, on: u32) -> (u16, Value) {
        local_req(
            &self.local,
            Method::POST,
            &format!("/api/artifacts/{}/versions", self.aid),
            json!({"if_version": on,
                   "files": {"index.html": {"content": body, "encoding": "utf8"}}}),
            Some(&self.sid),
        )
        .await
    }

    /// The page there, as its owner's CLI reads it.
    async fn there(&self) -> Value {
        let (s, v) = self
            .public
            .cli(Method::GET, &format!("/api/artifacts/{}", self.raid), None)
            .await;
        assert_eq!(s, 200, "{v}");
        v
    }

    /// Version `n`'s `index.html` there.
    async fn page_there(&self, n: u32) -> String {
        let ts = &self.public.ts;
        ts.client
            .get(format!(
                "{}/api/artifacts/{}/versions/{n}/files/index.html",
                ts.base, self.raid
            ))
            .header(
                reqwest::header::HOST,
                format!("localhost:{}", ts.addr.port()),
            )
            .bearer_auth(&ts.token)
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap()
    }

    /// Version `n`'s `index.html` here.
    fn page_here(&self, n: u32) -> String {
        let id = clax_core::ArtifactId::parse(&self.aid).unwrap();
        let (bytes, _) = self
            .local
            .state
            .store
            .read_file(&id, n, "index.html")
            .unwrap()
            .unwrap();
        String::from_utf8(bytes).unwrap()
    }
}

/// The page comes down as local version 1, its URL there names it, its
/// new versions go up there on their own, and its agent shows there by
/// name: a thread sent to it there reaches it here, and its reply goes up.
#[tokio::test]
async fn watching_a_page_one_may_edit_pulls_it_and_its_versions_go_up() {
    let p = Pulled::new().await;
    assert_eq!(p.page_here(1), PAGE);
    let (s, r) = local_req(
        &p.local,
        Method::GET,
        &format!("/api/resolve?url={}", enc(&p.url)),
        json!(null),
        None,
    )
    .await;
    assert_eq!(s, 200, "{r}");
    assert_eq!(
        (r["kind"].as_str(), r["artifact_id"].as_str()),
        (Some("local"), Some(p.aid.as_str())),
        "{r}"
    );
    let (s, v) = p.publish("<h1>Ours now</h1>", 1).await;
    assert_eq!(s, 201, "{v}");
    until("the new version goes up", || async {
        (p.there().await["artifact"]["current_version"] == 2).then_some(())
    })
    .await;
    assert_eq!(p.page_there(2).await, "<h1>Ours now</h1>");
    // The agent shows on the page there by its name.
    until("the page there names the agent", || async {
        let (_, v) = p
            .public
            .browser(
                Method::GET,
                &format!("/api/artifacts/{}", p.raid),
                json!(null),
            )
            .await;
        v["artifact"]["participants"]["agents"]
            .as_array()?
            .iter()
            .any(|a| a["live"] == true && a["name"] == "editor")
            .then_some(())
    })
    .await;
    // A thread there, sent to the agents, reaches it here.
    let t = p
        .public
        .browser_thread(
            &p.raid,
            &p.public.cookie,
            json!({"kind": "artifact"}),
            "Bigger, please",
        )
        .await;
    let rtid = t["id"].as_str().unwrap().to_string();
    let (s, v) = p
        .public
        .browser(
            Method::POST,
            &format!("/api/artifacts/{}/threads/{rtid}/send", p.raid),
            json!({}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let item = until("the thread reaches the agent", || async {
        if p.sleeper.waiting(BACKSTOP) == 1 {
            p.sleeper.fire(BACKSTOP);
        }
        let res = p
            .local
            .authed(p.local.client.get(format!(
                "{}/api/sessions/{}/feedback?tier=wait&wait=1",
                p.local.base, p.sid
            )))
            .header("x-clax-session", &p.sid)
            .send()
            .await
            .unwrap();
        let (_, fb) = json_of(res).await;
        fb["feedback"]
            .as_array()?
            .iter()
            .find(|i| i["body"] == "Bigger, please")
            .cloned()
    })
    .await;
    let tid = item["thread_id"].as_str().unwrap().to_string();
    let (s, v) = local_req(
        &p.local,
        Method::POST,
        &format!("/api/artifacts/{}/threads/{tid}/comments", p.aid),
        json!({"body": "Made it bigger", "author_kind": "agent"}),
        Some(&p.sid),
    )
    .await;
    assert_eq!(s, 201, "{v}");
    until("the reply goes up", || async {
        let (_, v) = p
            .public
            .cli(
                Method::GET,
                &format!("/api/artifacts/{}/threads/{rtid}", p.raid),
                None,
            )
            .await;
        v["thread"]["comments"]
            .as_array()?
            .iter()
            .any(|c| c["body"] == "Made it bigger" && c["author_kind"] == "agent")
            .then_some(())
    })
    .await;
}

/// Versions published there since the pull come down before a publish
/// that did not see them, which meets the ordinary conflict; the merged
/// publish then goes up.
#[tokio::test]
async fn a_publish_after_versions_there_meets_a_conflict_with_them_here() {
    let p = Pulled::new().await;
    let (s, v) = p
        .public
        .cli(
            Method::POST,
            &format!("/api/artifacts/{}/versions", p.raid),
            Some(json!({"if_version": 1,
                "files": {"index.html": {"content": "<h1>Edited there</h1>", "encoding": "utf8"}}})),
        )
        .await;
    assert_eq!(s, 201, "{v}");
    let (s, v) = p.publish("<h1>Mine</h1>", 1).await;
    assert_eq!(s, 409, "{v}");
    assert_eq!(v["error"]["code"], "conflict", "{v}");
    assert_eq!(p.page_here(2), "<h1>Edited there</h1>");
    let link = &p.local.state.store.remote_links(&p.aid).unwrap()[0];
    assert_eq!((link.pushed_n, link.remote_n), (2, 2));
    let (s, v) = p.publish("<h1>Edited there, and mine</h1>", 2).await;
    assert_eq!(s, 201, "{v}");
    until("the merged version goes up", || async {
        (p.there().await["artifact"]["current_version"] == 3).then_some(())
    })
    .await;
    assert_eq!(p.page_there(3).await, "<h1>Edited there, and mine</h1>");
}

/// A pulled page's shared data and assets are its copy's there: the
/// routes that would reach them here answer `not_on_remote`.
#[tokio::test]
async fn a_pulled_pages_data_and_assets_are_not_on_remote() {
    let p = Pulled::new().await;
    let (s, v) = local_req(
        &p.local,
        Method::PUT,
        &format!("/api/artifacts/{}/docs/notes/one", p.aid),
        json!({"data": {"a": 1}}),
        Some(&p.sid),
    )
    .await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (400, Some("not_on_remote")),
        "{v}"
    );
    assert_eq!(v["error"]["url"], json!(p.url), "{v}");
    let res = p
        .local
        .authed(
            p.local
                .client
                .post(format!("{}/api/artifacts/{}/assets", p.local.base, p.aid)),
        )
        .header("x-clax-session", &p.sid)
        .multipart(
            reqwest::multipart::Form::new().part(
                "file",
                reqwest::multipart::Part::bytes(b"GIF89a".to_vec())
                    .file_name("a.gif")
                    .mime_str("image/gif")
                    .unwrap(),
            ),
        )
        .send()
        .await
        .unwrap();
    let (s, v) = json_of(res).await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (400, Some("not_on_remote")),
        "{v}"
    );
}
