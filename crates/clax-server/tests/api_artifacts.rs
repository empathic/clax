use clax_testkit::TestServer;
use serde_json::json;

#[tokio::test]
async fn publish_get_list_roundtrip() {
    let ts = TestServer::spawn().await;
    let created = ts
        .publish("Report", &[("index.html", "<p>v1</p>"), ("app.js", "1")])
        .await;
    let id = created["artifact"]["id"].as_str().unwrap().to_string();
    assert_eq!(id.len(), 12);
    assert_eq!(created["version"]["n"], 1);
    assert_eq!(created["url"], format!("/a/{id}"));
    let got: serde_json::Value = ts
        .get(&format!("/api/artifacts/{id}"))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(got["artifact"]["title"], "Report");
    assert_eq!(got["versions"].as_array().unwrap().len(), 1);
    let list: serde_json::Value = ts.get("/api/artifacts").await.json().await.unwrap();
    assert_eq!(list["artifacts"].as_array().unwrap().len(), 1);
    let files: serde_json::Value = ts
        .get(&format!("/api/artifacts/{id}/files"))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(files["files"]["app.js"]["content_type"], "text/javascript");
}

#[tokio::test]
async fn republish_requires_matching_if_version() {
    let ts = TestServer::spawn().await;
    let created = ts.publish("R", &[("index.html", "<p>v1</p>")]).await;
    let id = created["artifact"]["id"].as_str().unwrap();
    let body = |v: serde_json::Value| json!({"if_version": v, "files": {"index.html": {"content": "<p>v2</p>"}}});
    let res = ts
        .post_json(&format!("/api/artifacts/{id}/versions"), body(json!(5)))
        .await;
    assert_eq!(res.status(), 409);
    let err: serde_json::Value = res.json().await.unwrap();
    assert_eq!(err["error"]["code"], "conflict");
    assert_eq!(err["error"]["current"], 1);
    let res = ts
        .post_json(
            &format!("/api/artifacts/{id}/versions"),
            json!({"files": {"index.html": {"content": "x"}}}),
        )
        .await;
    assert_eq!(res.status(), 400);
    let res = ts
        .post_json(&format!("/api/artifacts/{id}/versions"), body(json!(1)))
        .await;
    assert_eq!(res.status(), 201);
    let v: serde_json::Value = res.json().await.unwrap();
    assert_eq!(v["artifact"]["current_version"], 2);
    let res = ts.get(&format!("/api/artifacts/{id}/versions/2")).await;
    assert_eq!(res.status(), 200);
}

#[tokio::test]
async fn validation_errors_are_400_with_codes() {
    let ts = TestServer::spawn().await;
    let res = ts
        .post_json(
            "/api/artifacts",
            json!({"files": {"app.js": {"content": "1"}}}),
        )
        .await;
    assert_eq!(res.status(), 400);
    assert_eq!(
        res.json::<serde_json::Value>().await.unwrap()["error"]["code"],
        "missing_index"
    );
    let res = ts
        .post_json(
            "/api/artifacts",
            json!({"contract": "clax@1.0", "files": {"index.html": {"content": "1"}, "../x": {"content": "1"}}}),
        )
        .await;
    assert_eq!(
        res.json::<serde_json::Value>().await.unwrap()["error"]["code"],
        "invalid_path"
    );
    let res = ts
        .authed(
            ts.client
                .post(format!("{}/api/artifacts", ts.base))
                .header("content-type", "application/json")
                .body("{nope"),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 400);
    assert_eq!(
        res.json::<serde_json::Value>().await.unwrap()["error"]["code"],
        "invalid_json"
    );
}

/// A publish whose `icon.svg` breaks the icon rules is 400 `invalid_icon`,
/// with the rule broken in `rule` beside the sentence, on a new artifact
/// and on a new version alike.
#[tokio::test]
async fn a_bad_icon_is_invalid_icon_with_its_rule() {
    let ts = TestServer::spawn().await;
    let files =
        |icon: &str| json!({"index.html": {"content": "<p>x</p>"}, "icon.svg": {"content": icon}});
    let bad =
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 9 9"><script>x()</script></svg>"#;
    let res = ts
        .post_json("/api/artifacts", json!({"files": files(bad)}))
        .await;
    assert_eq!(res.status(), 400);
    let err: serde_json::Value = res.json().await.unwrap();
    assert_eq!(err["error"]["code"], "invalid_icon", "{err}");
    assert_eq!(err["error"]["rule"], "element", "{err}");
    assert!(
        err["error"]["message"]
            .as_str()
            .unwrap()
            .starts_with("icon.svg uses <script>"),
        "{err}"
    );
    let created = ts.publish("Iconic", &[("index.html", "<p>x</p>")]).await;
    let id = created["artifact"]["id"].as_str().unwrap();
    let res = ts
        .post_json(
            &format!("/api/artifacts/{id}/versions"),
            json!({"if_version": 1, "files": files(r#"<svg viewBox="0 0 9 8"/>"#)}),
        )
        .await;
    assert_eq!(res.status(), 400);
    let err: serde_json::Value = res.json().await.unwrap();
    assert_eq!(err["error"]["code"], "invalid_icon", "{err}");
    assert_eq!(err["error"]["rule"], "view_box", "{err}");
}

#[tokio::test]
async fn patch_and_delete() {
    let ts = TestServer::spawn().await;
    let created = ts.publish("R", &[("index.html", "<p>v1</p>")]).await;
    let id = created["artifact"]["id"].as_str().unwrap();
    let res = ts
        .authed(
            ts.client
                .patch(format!("{}/api/artifacts/{id}", ts.base))
                .json(&json!({"pinned": true, "title": "New"})),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let a: serde_json::Value = res.json().await.unwrap();
    assert_eq!(a["artifact"]["pinned"], true);
    assert_eq!(a["artifact"]["title"], "New");
    for (body, code) in [
        (json!({"title": "t".repeat(201)}), "title_too_long"),
        (json!({"description": "a\u{202E}b"}), "invalid_args"),
        (json!({"icon": "chart\nmap"}), "invalid_args"),
        (json!({"title": "\n\t"}), "invalid_args"),
    ] {
        let res = ts
            .authed(
                ts.client
                    .patch(format!("{}/api/artifacts/{id}", ts.base))
                    .json(&body),
            )
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 400, "{body}");
        let err: serde_json::Value = res.json().await.unwrap();
        assert_eq!(err["error"]["code"], code, "{body}");
    }
    let res = ts
        .authed(ts.client.delete(format!("{}/api/artifacts/{id}", ts.base)))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 204);
    assert_eq!(ts.get(&format!("/api/artifacts/{id}")).await.status(), 404);
    assert_eq!(ts.get("/api/artifacts/not-an-id").await.status(), 400);
}

#[tokio::test]
async fn deleted_artifact_hides_versions_files_and_patch() {
    let ts = TestServer::spawn().await;
    let created = ts.publish("R", &[("index.html", "<p>v1</p>")]).await;
    let id = created["artifact"]["id"].as_str().unwrap();
    let res = ts
        .authed(ts.client.delete(format!("{}/api/artifacts/{id}", ts.base)))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 204);
    for p in ["versions", "versions/1", "files"] {
        assert_eq!(
            ts.get(&format!("/api/artifacts/{id}/{p}")).await.status(),
            404,
            "{p}"
        );
    }
    let res = ts
        .authed(
            ts.client
                .patch(format!("{}/api/artifacts/{id}", ts.base))
                .json(&json!({"title": "x"})),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 404);
}

#[tokio::test]
async fn oversized_publish_is_413_body_too_large() {
    let ts = TestServer::spawn().await;
    let mut body = br#"{"files":{"index.html":{"content":""#.to_vec();
    body.resize(body.len() + 97 * 1024 * 1024, b'x');
    body.extend_from_slice(br#""}}}"#);
    let sent = ts
        .authed(
            ts.client
                .post(format!("{}/api/artifacts", ts.base))
                .header("content-type", "application/json")
                .body(reqwest::Body::from(body)),
        )
        .send()
        .await;
    // The daemon answers as soon as the body passes the cap and may close
    // the connection before the client has sent the rest: then the client
    // sees the reset while sending, not the answer.
    match sent {
        Ok(res) => {
            assert_eq!(res.status(), 413);
            assert_eq!(
                res.json::<serde_json::Value>().await.unwrap()["error"]["code"],
                "body_too_large"
            );
        }
        Err(e) => assert!(
            e.is_request() || e.is_body(),
            "the send failed for another reason: {e:?}"
        ),
    }
    // Either way nothing was published.
    let list = ts.get("/api/artifacts").await;
    assert_eq!(list.status(), 200);
    let list: serde_json::Value = list.json().await.unwrap();
    assert_eq!(
        list["artifacts"].as_array().map(Vec::len),
        Some(0),
        "{list}"
    );
}

#[tokio::test]
async fn bad_path_param_is_json_400() {
    let ts = TestServer::spawn().await;
    let res = ts.get("/api/artifacts/7q3k9mzx2b4t/versions/abc").await;
    assert_eq!(res.status(), 400);
    assert_eq!(
        res.json::<serde_json::Value>().await.unwrap()["error"]["code"],
        "invalid_path_param"
    );
}

#[tokio::test]
async fn patch_rejects_unknown_fields() {
    let ts = TestServer::spawn().await;
    let created = ts.publish("R", &[("index.html", "<p>v1</p>")]).await;
    let id = created["artifact"]["id"].as_str().unwrap();
    let res = ts
        .authed(
            ts.client
                .patch(format!("{}/api/artifacts/{id}", ts.base))
                .json(&json!({"current_version": 7})),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 400);
    assert_eq!(
        res.json::<serde_json::Value>().await.unwrap()["error"]["code"],
        "invalid_json"
    );
}

#[tokio::test]
async fn corrupt_row_is_left_out_of_the_list_and_named_on_lookup() {
    let ts = TestServer::spawn().await;
    let good = ts.publish("Good", &[("index.html", "g")]).await;
    let bad = ts.publish("Bad", &[("index.html", "b")]).await;
    let good_id = good["artifact"]["id"].as_str().unwrap().to_string();
    let bad_id = bad["artifact"]["id"].as_str().unwrap().to_string();
    rusqlite::Connection::open(ts.home.db_path())
        .unwrap()
        .execute(
            "UPDATE artifacts SET capabilities_json = 'nope' WHERE id = ?1",
            [&bad_id],
        )
        .unwrap();

    let res = ts.get("/api/artifacts").await;
    assert_eq!(res.status(), 200);
    let list: serde_json::Value = res.json().await.unwrap();
    let ids: Vec<&str> = list["artifacts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [good_id.as_str()]);

    let res = ts.get(&format!("/api/artifacts/{bad_id}")).await;
    assert_eq!(res.status(), 500);
    let body: serde_json::Value = res.json().await.unwrap();
    assert_eq!(body["error"]["code"], "corrupt");
    let message = body["error"]["message"].as_str().unwrap();
    assert!(message.contains(&bad_id), "{message}");
}

#[tokio::test]
async fn an_artifact_made_without_a_title_shows_its_pages_until_it_has_its_own() {
    let ts = TestServer::spawn().await;
    let page = json!({"index.html": {"content": "<title> From &amp; the\n page </title><p>1"}});
    for body in [
        json!({"files": page}),
        json!({"title": null, "files": page}),
        json!({"title": "  ", "files": page}),
    ] {
        let res = ts.post_json("/api/artifacts", body.clone()).await;
        assert_eq!(res.status(), 201, "{body}");
        let v: serde_json::Value = res.json().await.unwrap();
        assert_eq!(v["artifact"]["title"], "From & the page", "{body}");
        assert_eq!(v["artifact"]["untitled"], true, "{body}");
    }
    // A page that names no title: Untitled.
    let res = ts
        .post_json(
            "/api/artifacts",
            json!({"files": {"index.html": {"content": "<p>1"}}}),
        )
        .await;
    assert_eq!(res.status(), 201);
    let v: serde_json::Value = res.json().await.unwrap();
    assert_eq!(v["artifact"]["title"], "Untitled");
    assert_eq!(v["artifact"]["untitled"], true);
    let id = v["artifact"]["id"].as_str().unwrap().to_string();
    let path = format!("/api/artifacts/{id}/versions");
    let mut n = 1;
    let mut publish = async |files: serde_json::Value, title: Option<&str>| {
        let mut body = json!({"if_version": n, "files": files});
        if let Some(t) = title {
            body["title"] = json!(t);
        }
        let res = ts.post_json(&path, body).await;
        assert_eq!(res.status(), 201);
        n += 1;
        let v: serde_json::Value = res.json().await.unwrap();
        v["artifact"].clone()
    };
    let page = |html: &str| json!({"index.html": {"content": html}});
    // A later page's title names it; a page that names none keeps it.
    let a = publish(page("<title>Named</title>"), None).await;
    assert_eq!(a["title"], "Named");
    assert_eq!(a["untitled"], true);
    let a = publish(page("<p>3"), None).await;
    assert_eq!(a["title"], "Named");
    let a = publish(page("<title>Renamed by the page</title>"), None).await;
    assert_eq!(a["title"], "Renamed by the page");
    // A title of its own: pages no longer change it.
    let a = publish(page("<title>Other</title>"), Some("Own")).await;
    assert_eq!(a["title"], "Own");
    assert!(a.get("untitled").is_none(), "{a}");
    let a = publish(page("<title>Later</title>"), None).await;
    assert_eq!(a["title"], "Own");
    let list: serde_json::Value = ts.get("/api/artifacts").await.json().await.unwrap();
    let titles: Vec<&str> = list["artifacts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["title"].as_str().unwrap())
        .collect();
    assert_eq!(
        titles.iter().filter(|t| **t == "From & the page").count(),
        3
    );
    assert!(titles.contains(&"Own"), "{titles:?}");
}

#[tokio::test]
async fn renaming_sets_a_title_of_its_own_and_a_blank_one_makes_it_untitled() {
    let ts = TestServer::spawn().await;
    let created = ts
        .publish("Given", &[("index.html", "<title>From the page</title>")])
        .await;
    let id = created["artifact"]["id"].as_str().unwrap();
    assert!(created["artifact"].get("untitled").is_none());
    let mut rx = ts.events.subscribe();
    let patch = async |body: serde_json::Value| {
        let res = ts
            .authed(
                ts.client
                    .patch(format!("{}/api/artifacts/{id}", ts.base))
                    .json(&body),
            )
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 200, "{body}");
        let v: serde_json::Value = res.json().await.unwrap();
        v["artifact"].clone()
    };
    let a = patch(json!({"title": "Renamed"})).await;
    assert_eq!(a["title"], "Renamed");
    assert!(a.get("untitled").is_none(), "{a}");
    // Blank: untitled, showing the page's title.
    let a = patch(json!({"title": ""})).await;
    assert_eq!(a["title"], "From the page");
    assert_eq!(a["untitled"], true);
    let got: serde_json::Value = ts
        .get(&format!("/api/artifacts/{id}"))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(got["artifact"]["title"], "From the page");
    assert_eq!(got["artifact"]["untitled"], true);
    // Each rename is told to the artifact's and the gallery's streams.
    let mut told = 0;
    while let Ok(e) = rx.try_recv() {
        if let clax_core::Event::ArtifactMeta { artifact_id } = e.event {
            assert_eq!(artifact_id, id);
            told += 1;
        }
    }
    assert_eq!(told, 2);
    // A pin alone changes no text: nothing is told.
    patch(json!({"pinned": true})).await;
    assert!(
        std::iter::from_fn(|| rx.try_recv().ok())
            .all(|e| !matches!(e.event, clax_core::Event::ArtifactMeta { .. }))
    );
    // A page with no title of its own: Untitled.
    let bare = ts.publish("Bare", &[("index.html", "<p>no title")]).await;
    let bid = bare["artifact"]["id"].as_str().unwrap();
    let res = ts
        .authed(
            ts.client
                .patch(format!("{}/api/artifacts/{bid}", ts.base))
                .json(&json!({"title": "   "})),
        )
        .send()
        .await
        .unwrap();
    let v: serde_json::Value = res.json().await.unwrap();
    assert_eq!(v["artifact"]["title"], "Untitled");
    assert_eq!(v["artifact"]["untitled"], true);
    // Without the token, a browser that may not update it is refused.
    let res = ts
        .client
        .patch(format!("{}/api/artifacts/{bid}", ts.base))
        .json(&json!({"title": "Sneaky"}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 401);
}

#[tokio::test]
async fn a_new_version_keeps_the_title_and_refuses_a_blank_one() {
    let ts = TestServer::spawn().await;
    let created = ts.publish("Titled", &[("index.html", "<p>1")]).await;
    let id = created["artifact"]["id"].as_str().unwrap();
    let res = ts
        .post_json(
            &format!("/api/artifacts/{id}/versions"),
            json!({"if_version": 1, "files": {"index.html": {"content": "<p>2"}}}),
        )
        .await;
    assert_eq!(res.status(), 201);
    let v: serde_json::Value = res.json().await.unwrap();
    assert_eq!(v["artifact"]["title"], "Titled");
    // A blank title on an update is refused, not stored.
    let res = ts
        .post_json(
            &format!("/api/artifacts/{id}/versions"),
            json!({"title": "\n\t", "files": {"index.html": {"content": "<p>3"}}}),
        )
        .await;
    assert_eq!(res.status(), 400);
    let err: serde_json::Value = res.json().await.unwrap();
    assert_eq!(err["error"]["code"], "invalid_args");
    let a: serde_json::Value = ts
        .get(&format!("/api/artifacts/{id}"))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(a["artifact"]["title"], "Titled");
}

#[tokio::test]
async fn a_page_publish_is_announced_by_page() {
    let ts = TestServer::spawn().await;
    let a = ts
        .publish("Poll", &[("index.html", "<!doctype html><body>0</body>")])
        .await;
    let aid = a["artifact"]["id"].as_str().unwrap().to_string();
    let mut events = ts.events(&format!("?artifact={aid}")).await;
    let body = json!({"if_version": 1, "files": {"index.html": {"content": "<!doctype html><body>1</body>", "encoding": "utf8"}}});
    let res = ts
        .authed(
            ts.client
                .post(format!("{}/api/artifacts/{aid}/versions", ts.base)),
        )
        .header("x-clax-via", "page")
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 201);
    assert_eq!(
        events.next_named("version").await,
        json!({"type": "version", "artifact_id": aid, "n": 2, "by_page": true})
    );
    let body = json!({"if_version": 2, "files": {"index.html": {"content": "<p>agent</p>", "encoding": "utf8"}}});
    assert_eq!(
        ts.post_json(&format!("/api/artifacts/{aid}/versions"), body)
            .await
            .status(),
        201
    );
    assert_eq!(
        events.next_named("version").await,
        json!({"type": "version", "artifact_id": aid, "n": 3}),
        "by_page is omitted when false"
    );
}

#[tokio::test]
async fn a_new_artifact_that_declares_no_root_contract_is_given_one() {
    let ts = TestServer::spawn().await;
    let page = json!({"content": "<p>"});
    // A page that calls nothing of the legacy runtime is clax@1.0, named
    // in the version's clax.json, and the answer says so.
    for body in [
        json!({"title": "None", "files": {"index.html": page}}),
        json!({"title": "Sent", "files": {"index.html": page,
            "clax.json": {"content": "{\"capabilities\": {}}"}}}),
        json!({"title": "Caps", "capabilities": {"db": {}}, "files": {"index.html": page}}),
    ] {
        let (s, v) = publish_body(&ts, None, 0, body.clone()).await;
        assert_eq!(s, 201, "{body}: {v}");
        assert_eq!(v["artifact"]["contract_version"], "clax@1.0", "{v}");
        let aid = v["artifact"]["id"].as_str().unwrap();
        let written: serde_json::Value = version_file(&ts, aid, 1, "clax.json")
            .await
            .json()
            .await
            .unwrap();
        assert_eq!(written["contract"], "clax@1.0", "{body}: {written}");
        let said = v["warnings"][0].as_str().expect("said which root");
        assert!(
            said.contains("no contract was declared, so this version is served under \"clax@1.0\""),
            "{said}"
        );
    }
    // A new page that calls the legacy runtime is served it, under the
    // legacy root by name, and told how to move to clax@1.0.
    let legacy =
        json!({"content": "<script>\nconst db = await window.claude.use(\"db\");\n</script>"});
    let (s, v) = publish_body(
        &ts,
        None,
        0,
        json!({"title": "Old", "files": {"index.html": legacy}}),
    )
    .await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(v["artifact"]["contract_version"], "0.3.0", "{v}");
    let aid = v["artifact"]["id"].as_str().unwrap();
    let written: serde_json::Value = version_file(&ts, aid, 1, "clax.json")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(written["contract"], "claude@0.3", "{written}");
    let warnings = v["warnings"].as_array().expect("said which root");
    assert_eq!(warnings.len(), 1, "{v}");
    let said = warnings[0].as_str().unwrap();
    assert!(said.contains("served under \"claude@0.3\""), "{said}");
    assert!(
        said.contains("`await window.claude.use(\"x\")` becomes `window.clax.x` once `await clax.x.available` is true"),
        "{said}"
    );
    let html = ts.site_get(aid, "/_clax/v/1/").await.text().await.unwrap();
    assert!(html.contains("data-contract=\"0.3.0\""), "{html}");
    // A publish that declares its root is told nothing.
    let (s, v) = publish_body(
        &ts,
        None,
        0,
        json!({"title": "Named", "contract": "claude@0.3", "files": {"index.html": page}}),
    )
    .await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(v["artifact"]["contract_version"], "0.3.0", "{v}");
    assert!(v.get("warnings").is_none(), "{v}");
}

#[tokio::test]
async fn a_publish_warns_of_page_text_that_still_calls_window_claude() {
    let ts = TestServer::spawn().await;
    let calls = "<!doctype html><script>\nconst db = await window.claude.use(\"db\");\nimg.src = claude.assetUrl(id);\n</script>";
    let (s, v) = publish_body(
        &ts,
        None,
        0,
        json!({"contract": "clax@1.0", "files": {"index.html": {"content": calls},
            "app.js": {"content": "clax.db.available;\nwindow.claude.use(\"room\");\n"}}}),
    )
    .await;
    assert_eq!(s, 201, "{v}");
    let warnings = v["warnings"].as_array().expect("warned");
    assert_eq!(warnings.len(), 1, "{v}");
    let w = warnings[0].as_str().unwrap();
    assert!(
        w.starts_with("these lines call window.claude, which this version is not served: app.js:2, index.html:2, index.html:3; "),
        "{w}"
    );
    assert!(
        w.contains("`claude.assetUrl(id)` becomes `clax.assetUrl(id)`"),
        "{w}"
    );
    let aid = v["artifact"]["id"].as_str().unwrap().to_string();
    // A version whose files call it no longer is published without one.
    let clean =
        json!({"files": {"index.html": {"content": "<!doctype html><p>clax</p>"}, "app.js": null}});
    let (s, v) = publish_body(&ts, Some(&aid), 1, clean).await;
    assert_eq!(s, 201, "{v}");
    assert!(v.get("warnings").is_none(), "{v}");
}

#[tokio::test]
async fn a_publish_says_which_claxen_it_cannot_frame_and_what_to_change() {
    let ts = TestServer::spawn().await;
    let made = |v: &serde_json::Value| v["artifact"]["id"].as_str().unwrap().to_string();
    let game = made(&ts.publish("Game", &[("index.html", "<p>game")]).await);
    // A gallery that frames the game's shell address, set from a string in
    // its script, and declares nothing.
    let shell = format!("http://localhost:{}/a/{game}", ts.addr.port());
    let gallery = |url: &str| {
        format!(
            "<!doctype html><iframe id=\"f\"></iframe><script>const games = [{{url: \"{url}\"}}]; f.src = games[0].url;</script>"
        )
    };
    let body = |html: String, caps: serde_json::Value| json!({"contract": "clax@1.0", "capabilities": caps, "files": {"index.html": {"content": html}}});
    let (s, v) = publish_body(&ts, None, 0, body(gallery(&shell), json!({}))).await;
    assert_eq!(s, 201, "{v}");
    let a = made(&v);
    let root = format!("http://{}/", ts.site_host(&game));
    let share =
        format!("clax {game} must declare {{\"frame\":{{\"share\":[\"{a}\"]}}}} (or \"*\")");
    let sites = format!(
        "declare {{\"frame\":{{\"sites\":[\"{game}\"]}}}} in this clax's clax.json, which its person then approves in Clax"
    );
    let keep = format!("keep {{\"frame\":{{\"sites\":[\"{game}\"]}}}} declared in clax.json");
    assert_eq!(
        v["warnings"],
        json!([format!(
            "index.html: this page names clax {game} by its shell address, {shell}, which is for a link and is blocked in a frame. If this page shows it in an <iframe>: frame its site root, {root}; {sites}; and {share}, if it does not yet"
        )])
    );
    // The game's site root, undeclared.
    let (s, v) = publish_body(&ts, Some(&a), 1, body(gallery(&root), json!({}))).await;
    assert_eq!(s, 201, "{v}");
    let w = v["warnings"][0].as_str().expect("warned");
    assert!(
        w.contains("does not declare in frame.sites") && w.contains(&sites),
        "{w}"
    );
    // Declared: what is left is the game's to share.
    let declared = json!({"frame": {"sites": [game, "8r4m0nay3c5v"]}});
    // Declared, but the script still sets the shell address.
    let (s, v) = publish_body(&ts, Some(&a), 2, body(gallery(&shell), declared.clone())).await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(v["warnings"].as_array().map(Vec::len), Some(1), "{v}");
    let w = v["warnings"][0].as_str().unwrap();
    assert!(
        w.contains(&format!("by its shell address, {shell},")) && w.contains(&keep),
        "{w}"
    );
    let (s, v) = publish_body(&ts, Some(&a), 3, body(gallery(&root), declared.clone())).await;
    assert_eq!(s, 201, "{v}");
    let unshared = json!([format!(
        "clax {game} does not yet let this clax show it, so a frame of it is blocked: {share}"
    )]);
    assert_eq!(
        v["warnings"], unshared,
        "and the clax that does not exist is not mentioned"
    );
    // A publish that sends no declaration is held to the one it carries.
    let carried = json!({"files": {"index.html": {"content": gallery(&root)}}});
    let (s, v) = publish_body(&ts, Some(&a), 4, carried).await;
    assert_eq!((s, &v["warnings"]), (201, &unshared), "{v}");
    // Shared: nothing is left to say.
    let shared = body("<p>game".into(), json!({"frame": {"share": [a]}}));
    let (s, v) = publish_body(&ts, Some(&game), 1, shared).await;
    assert_eq!(s, 201, "{v}");
    assert!(v.get("warnings").is_none(), "{v}");
    let (s, v) = publish_body(&ts, Some(&a), 5, body(gallery(&root), declared)).await;
    assert_eq!(s, 201, "{v}");
    assert!(v.get("warnings").is_none(), "{v}");
}

#[tokio::test]
async fn a_publish_is_told_of_an_undeclared_clax_whose_address_its_script_makes() {
    let ts = TestServer::spawn().await;
    let made = |v: &serde_json::Value| v["artifact"]["id"].as_str().unwrap().to_string();
    let game = made(&ts.publish("Game", &[("index.html", "<p>game")]).await);
    let page = |id: &str| {
        format!(
            "<iframe id=f></iframe><script>f.src = location.protocol + \"//\" + location.host.replace(/^[^.]+/, \"{id}\") + \"/\";</script>"
        )
    };
    let body = |html: String, contract: &str| json!({"contract": contract, "capabilities": {}, "files": {"index.html": {"content": html}}});
    let (s, v) = publish_body(&ts, None, 0, body(page(&game), "clax@1.0")).await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(v["warnings"].as_array().map(Vec::len), Some(1), "{v}");
    let starts = format!(
        "index.html: this page names clax {game}, which this version does not declare in frame.sites"
    );
    assert!(
        v["warnings"][0].as_str().unwrap().starts_with(&starts),
        "{v}"
    );
    // A string that only looks like an ID names nothing.
    let a = made(&v);
    let (s, v) = publish_body(&ts, Some(&a), 1, body(page("8r4m0nay3c5v"), "clax@1.0")).await;
    assert_eq!(s, 201, "{v}");
    assert!(v.get("warnings").is_none(), "{v}");
    // A legacy version may declare `frame` too, and is told of what it puts.
    let (s, v) = publish_body(&ts, None, 0, body(page(&game), "claude@0.3")).await;
    assert_eq!(s, 201, "{v}");
    let said = v["warnings"].to_string();
    assert!(said.contains(&starts), "{v}");
    let legacy = made(&v);
    let next = json!({"files": {"index.html": {"content": "<p>x"}, "game.html": {"content": page(&game)}}});
    let (s, v) = publish_body(&ts, Some(&legacy), 1, next).await;
    assert_eq!(s, 201, "{v}");
    assert!(
        v["warnings"]
            .to_string()
            .contains("game.html: this page names"),
        "{v}"
    );
    // Not of what it carries.
    let next = json!({"files": {"index.html": {"content": "<p>y"}}});
    let (s, v) = publish_body(&ts, Some(&legacy), 2, next).await;
    assert_eq!(s, 201, "{v}");
    assert!(v.get("warnings").is_none(), "{v}");
}

#[tokio::test]
async fn a_legacy_page_moved_to_clax_1_0_is_warned_of_its_carried_window_claude_calls() {
    let ts = TestServer::spawn().await;
    let a = ts
        .publish(
            "Poll",
            &[
                ("index.html", "<!doctype html><body>0</body>"),
                ("app.js", "const db = await window.claude.use(\"db\");\n"),
            ],
        )
        .await;
    let aid = a["artifact"]["id"].as_str().unwrap().to_string();
    ts.store
        .make_legacy_for_test(&clax_core::ArtifactId::parse(&aid).unwrap(), 1);
    // The page moves to clax@1.0 sending index.html and clax.json: app.js
    // is carried, and still calls it.
    let body = json!({"files": {"index.html": {"content": "<!doctype html><body>1</body>"},
        "clax.json": {"content": "{\"contract\": \"clax@1.0\", \"capabilities\": {}}"}}});
    let (s, v) = publish_body(&ts, Some(&aid), 1, body).await;
    assert_eq!(s, 201, "{v}");
    let w = v["warnings"][0].as_str().expect("warned");
    assert!(
        w.starts_with(
            "these lines call window.claude, which this version is not served: app.js:1; "
        ),
        "{w}"
    );
}

#[tokio::test]
async fn a_legacy_page_moved_by_the_contract_argument_alone_is_warned_of_its_carried_calls() {
    let ts = TestServer::spawn().await;
    let a = ts
        .publish(
            "Poll",
            &[
                ("index.html", "<!doctype html><body>0</body>"),
                (
                    "app.js",
                    "clax.db.available;\nconst db = await window.claude.use(\"db\");\n",
                ),
            ],
        )
        .await;
    let aid = a["artifact"]["id"].as_str().unwrap().to_string();
    ts.store
        .make_legacy_for_test(&clax_core::ArtifactId::parse(&aid).unwrap(), 1);
    // The page moves to clax@1.0 by the contract argument, sending the
    // index.html every publish sends and no clax.json: app.js is carried,
    // and still calls window.claude.
    let body = json!({"contract": "clax@1.0",
        "files": {"index.html": {"content": "<!doctype html><body>1</body>"}}});
    let (s, v) = publish_body(&ts, Some(&aid), 1, body).await;
    assert_eq!(s, 201, "{v}");
    let w = v["warnings"][0].as_str().expect("warned");
    assert!(
        w.starts_with(
            "these lines call window.claude, which this version is not served: app.js:2; "
        ),
        "{w}"
    );
}

#[tokio::test]
async fn a_legacy_pages_own_publish_stays_on_the_legacy_root() {
    let ts = TestServer::spawn().await;
    let a = ts
        .publish("Poll", &[("index.html", "<!doctype html><body>0</body>")])
        .await;
    let aid = a["artifact"]["id"].as_str().unwrap().to_string();
    ts.store
        .make_legacy_for_test(&clax_core::ArtifactId::parse(&aid).unwrap(), 1);
    let body = json!({"if_version": 1, "files": {"index.html": {"content": "<!doctype html><body>1</body>", "encoding": "utf8"}}});
    let res = ts
        .authed(
            ts.client
                .post(format!("{}/api/artifacts/{aid}/versions", ts.base)),
        )
        .header("x-clax-via", "page")
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 201);
    let v: serde_json::Value = res.json().await.unwrap();
    assert_eq!(v["artifact"]["contract_version"], "0.3.0", "{v}");
    // The new version names the root it carries, and both are served
    // window.claude.
    let written: serde_json::Value = version_file(&ts, &aid, 2, "clax.json")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(written["contract"], "claude@0.3", "{written}");
    for n in [1, 2] {
        let html = ts
            .site_get(&aid, &format!("/_clax/v/{n}/"))
            .await
            .text()
            .await
            .unwrap();
        assert!(html.contains("data-contract=\"0.3.0\""), "{n}: {html}");
    }
}

async fn patch(ts: &TestServer, aid: &str, body: serde_json::Value) -> reqwest::Response {
    ts.authed(ts.client.patch(format!("{}/api/artifacts/{aid}", ts.base)))
        .json(&body)
        .send()
        .await
        .unwrap()
}

#[tokio::test]
async fn patch_replaces_the_capabilities_declaration() {
    let ts = TestServer::spawn().await;
    // A version with no clax.json (published before root contracts), so
    // PATCH declares (see patch_cannot_change_a_declaration_clax_json_owns).
    let res = ts
        .post_json(
            "/api/artifacts",
            json!({"contract": "clax@1.0", "title": "T", "files": {"index.html": {"content": "<p>", "encoding": "utf8"}}}),
        )
        .await;
    let aid = res.json::<serde_json::Value>().await.unwrap()["artifact"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    ts.store
        .make_legacy_for_test(&clax_core::ArtifactId::parse(&aid).unwrap(), 1);
    let v: serde_json::Value = patch(&ts, &aid, json!({"capabilities": {"artifact": {}}}))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        v["artifact"]["capabilities"],
        json!({"artifact": {}}),
        "a full set, not a merge"
    );
    let v: serde_json::Value = patch(&ts, &aid, json!({"title": "Renamed"}))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        v["artifact"]["capabilities"],
        json!({"artifact": {}}),
        "omitted keeps"
    );
    let v: serde_json::Value = patch(&ts, &aid, json!({"capabilities": {}}))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(v["artifact"]["capabilities"], json!({}), "{{}} clears");
    let res = patch(
        &ts,
        &aid,
        json!({"capabilities": {"db": {"rules": [{"path": "a/{self}/b"}]}}}),
    )
    .await;
    assert_eq!(res.status(), 400);
    assert_eq!(
        res.json::<serde_json::Value>().await.unwrap()["error"]["code"],
        "invalid_capabilities"
    );
    let res = ts
        .client
        .patch(format!("{}/api/artifacts/{aid}", ts.base))
        .json(&json!({"capabilities": {}}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 401);
}

#[tokio::test]
async fn publish_capabilities_are_a_full_set_and_validated() {
    let ts = TestServer::spawn().await;
    let page = |caps: Option<serde_json::Value>, v: Option<u32>| {
        let mut b = json!({"contract": "clax@1.0", "title": "T", "files": {"index.html": {"content": "<p>", "encoding": "utf8"}}});
        if let Some(c) = caps {
            b["capabilities"] = c;
        }
        if let Some(n) = v {
            b["if_version"] = json!(n);
        }
        b
    };
    let res = ts
        .post_json(
            "/api/artifacts",
            page(Some(json!({"db": {}, "user": {}})), None),
        )
        .await;
    let aid = res.json::<serde_json::Value>().await.unwrap()["artifact"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let url = format!("/api/artifacts/{aid}/versions");
    let caps = |r: serde_json::Value| r["artifact"]["capabilities"].clone();
    assert_eq!(
        caps(
            ts.post_json(&url, page(Some(json!({"artifact": {}})), Some(1)))
                .await
                .json()
                .await
                .unwrap()
        ),
        json!({"artifact": {}})
    );
    assert_eq!(
        caps(
            ts.post_json(&url, page(None, Some(2)))
                .await
                .json()
                .await
                .unwrap()
        ),
        json!({"artifact": {}})
    );
    assert_eq!(
        caps(
            ts.post_json(&url, page(Some(json!({})), Some(3)))
                .await
                .json()
                .await
                .unwrap()
        ),
        json!({})
    );
    let bad = ts
        .post_json(
            &url,
            page(Some(json!({"comments": {"composer_only": "yes"}})), Some(4)),
        )
        .await;
    assert_eq!(bad.status(), 400);
}

#[tokio::test]
async fn a_read_declaration_naming_its_own_artifact_is_refused() {
    let ts = TestServer::spawn().await;
    let created = ts.publish("A", &[("index.html", "<p>v1</p>")]).await;
    let aid = created["artifact"]["id"].as_str().unwrap().to_string();
    // No clax.json owns its declaration, so PATCH declares.
    ts.store
        .make_legacy_for_test(&clax_core::ArtifactId::parse(&aid).unwrap(), 1);
    let other = ts.publish("B", &[("index.html", "<p>b</p>")]).await;
    let bid = other["artifact"]["id"].as_str().unwrap().to_string();
    let code = |v: serde_json::Value| v["error"]["code"].clone();
    for caps in [
        json!({"db": {"read": [bid, aid]}}),
        json!({"db": {"share": {"read": [aid]}}}),
        json!({"frame": {"sites": [bid, aid]}}),
        json!({"frame": {"share": [aid]}}),
    ] {
        let res = patch(&ts, &aid, json!({"capabilities": caps})).await;
        assert_eq!(res.status(), 400, "PATCH {caps}");
        assert_eq!(code(res.json().await.unwrap()), "invalid_capabilities");
        let res = ts
            .post_json(
                &format!("/api/artifacts/{aid}/versions"),
                json!({"if_version": 1, "capabilities": caps,
                       "files": {"index.html": {"content": "<p>v2</p>", "encoding": "utf8"}}}),
            )
            .await;
        assert_eq!(res.status(), 400, "publish {caps}");
        assert_eq!(code(res.json().await.unwrap()), "invalid_capabilities");
    }
    let got: serde_json::Value = ts
        .authed(ts.client.get(format!("{}/api/artifacts/{aid}", ts.base)))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(got["artifact"]["current_version"], 1, "{got}");
    assert_eq!(got["artifact"]["capabilities"], json!({}), "{got}");
    let res = patch(&ts, &aid, json!({"capabilities": {"db": {"read": [bid]}}})).await;
    assert_eq!(res.status(), 200, "naming another artifact is accepted");
}

/// A publish's status and body: a new artifact at `aid: None`, else a
/// version of `aid` on `if_version`.
async fn publish_body(
    ts: &TestServer,
    aid: Option<&str>,
    if_version: u32,
    mut body: serde_json::Value,
) -> (u16, serde_json::Value) {
    let url = match aid {
        None => {
            body["title"] = json!("T");
            "/api/artifacts".to_string()
        }
        Some(aid) => {
            body["if_version"] = json!(if_version);
            format!("/api/artifacts/{aid}/versions")
        }
    };
    let res = ts.post_json(&url, body).await;
    (res.status().as_u16(), res.json().await.unwrap())
}

/// The manifest declaring `caps` under `clax@1.0`, as the daemon writes it.
fn manifest(caps: serde_json::Value) -> clax_core::manifest::Manifest {
    clax_core::manifest::Manifest {
        contract: Some(clax_core::contract::Version::FIRST),
        capabilities: caps,
    }
}

async fn version_file(ts: &TestServer, aid: &str, n: u32, path: &str) -> reqwest::Response {
    ts.get(&format!("/api/artifacts/{aid}/versions/{n}/files/{path}"))
        .await
}

fn file_paths(v: &serde_json::Value) -> Vec<String> {
    v["version"]["files"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect()
}

#[tokio::test]
async fn a_publish_with_clax_json_declares_from_it() {
    let ts = TestServer::spawn().await;
    let manifest = "{\"contract\": \"clax@1.0\", \"capabilities\": {\"db\": {}}}";
    let (s, v) = publish_body(
        &ts,
        None,
        0,
        json!({"files": {"index.html": {"content": "<p>"}, "clax.json": {"content": manifest}}}),
    )
    .await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(v["artifact"]["capabilities"], json!({"db": {}}), "{v}");
    let aid = v["artifact"]["id"].as_str().unwrap().to_string();
    // The file is kept as it was sent, not rewritten.
    assert_eq!(
        version_file(&ts, &aid, 1, "clax.json")
            .await
            .text()
            .await
            .unwrap(),
        manifest
    );
    // A file that is not a manifest, or declares what does not validate,
    // publishes nothing.
    for (content, want) in [
        (
            "{\"capabilities\": {}, \"title\": \"x\"}",
            "invalid_manifest",
        ),
        ("[]", "invalid_manifest"),
        ("{\"capabilities\": ", "invalid_manifest"),
        (
            "{\"contract\": \"clax@1.0\", \"capabilities\": {\"comments\": {\"composer_only\": 1}}}",
            "invalid_capabilities",
        ),
    ] {
        let (s, v) = publish_body(
            &ts,
            Some(&aid),
            1,
            json!({"files": {"index.html": {"content": "<p>2"}, "clax.json": {"content": content}}}),
        )
        .await;
        assert_eq!((s, v["error"]["code"].as_str()), (400, Some(want)), "{v}");
    }
    let got: serde_json::Value = ts
        .get(&format!("/api/artifacts/{aid}"))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(got["artifact"]["current_version"], 1, "{got}");
    assert_eq!(got["artifact"]["capabilities"], json!({"db": {}}), "{got}");
}

#[tokio::test]
async fn a_capabilities_argument_that_differs_from_clax_json_is_not_followed() {
    let ts = TestServer::spawn().await;
    let files = || {
        json!({"index.html": {"content": "<p>"},
               "clax.json": {"content": "{\"contract\": \"clax@1.0\", \"capabilities\": {\"db\": {}}}"}})
    };
    let (s, v) = publish_body(
        &ts,
        None,
        0,
        json!({"capabilities": {"user": {}}, "files": files()}),
    )
    .await;
    // The file is the declaration, and the publisher is told the argument
    // was not followed: a Clax from before each version went up under its
    // own declaration sends the page's current capabilities beside an
    // earlier version's clax.json.
    assert_eq!(s, 201, "{v}");
    assert_eq!(v["artifact"]["capabilities"], json!({"db": {}}), "{v}");
    let said = v["warnings"][0].as_str().expect("told");
    assert!(
        said.starts_with("the capabilities argument was not followed"),
        "{said}"
    );
    assert!(
        said.contains("\"user\" is in the argument alone, \"db\" is in clax.json alone"),
        "{said}"
    );
    // The same declaration, or none (null is none), agrees with the file,
    // and nothing is said.
    let (s, v) = publish_body(
        &ts,
        None,
        0,
        json!({"capabilities": {"db": {}}, "files": files()}),
    )
    .await;
    assert_eq!(s, 201, "{v}");
    assert!(v.get("warnings").is_none(), "{v}");
    let aid = v["artifact"]["id"].as_str().unwrap().to_string();
    let (s, v) = publish_body(
        &ts,
        Some(&aid),
        1,
        json!({"capabilities": null, "files": files()}),
    )
    .await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(v["artifact"]["capabilities"], json!({"db": {}}), "{v}");
}

#[tokio::test]
async fn a_declaration_this_clax_does_not_serve_is_refused() {
    let ts = TestServer::spawn().await;
    let page = |m: serde_json::Value| json!({"index.html": {"content": "<p>"}, "clax.json": {"content": m.to_string()}});
    for (manifest, want, names) in [
        (
            json!({"contract": "clax@2.0", "capabilities": {}}),
            "contract_unsupported",
            "clax",
        ),
        (
            json!({"contract": "clax@1.0", "capabilities": {"db": {"version": "2.0"}}}),
            "contract_unsupported",
            "db",
        ),
        (
            json!({"contract": "clax@1.0", "capabilities": {"db": {"version": "1.1"}}}),
            "contract_unsupported",
            "db",
        ),
        (
            json!({"contract": "claude@0.3", "capabilities": {"db": {"version": "1.0"}}}),
            "invalid_manifest",
            "contract",
        ),
        (
            json!({"contract": "clax@1", "capabilities": {}}),
            "invalid_manifest",
            "contract",
        ),
        (
            json!({"contract": "clax@1.0", "capabilities": {"db": {"version": "1"}}}),
            "invalid_capabilities",
            "db.version",
        ),
    ] {
        let (s, v) = publish_body(&ts, None, 0, json!({"files": page(manifest.clone())})).await;
        assert_eq!(
            (s, v["error"]["code"].as_str()),
            (400, Some(want)),
            "{manifest}: {v}"
        );
        let message = v["error"]["message"].as_str().unwrap();
        assert!(message.contains(names), "{manifest}: {message}");
    }
    let list: serde_json::Value = ts.get("/api/artifacts").await.json().await.unwrap();
    assert_eq!(list["artifacts"], json!([]), "nothing is published");
    // The argument and the root the file names must agree, as capabilities
    // must (a file that names none takes the argument's).
    let (s, v) = publish_body(
        &ts,
        None,
        0,
        json!({"contract": "clax@1.0",
            "files": page(json!({"contract": "claude@0.3", "capabilities": {}}))}),
    )
    .await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (400, Some("manifest_mismatch")),
        "{v}"
    );
}

#[tokio::test]
async fn capability_versions_take_the_previous_versions_root() {
    let ts = TestServer::spawn().await;
    let (s, v) = publish_body(
        &ts,
        None,
        0,
        json!({"contract": "clax@1.0", "files": {"index.html": {"content": "<p>"}}}),
    )
    .await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(v["artifact"]["contract_version"], "clax@1.0", "{v}");
    let aid = v["artifact"]["id"].as_str().unwrap().to_string();
    // The previous version's root carries, so capabilities alone may declare versions.
    let (s, v) = publish_body(
        &ts,
        Some(&aid),
        1,
        json!({"capabilities": {"db": {"version": "1.0"}}, "files": {"index.html": {"content": "<p>2"}}}),
    )
    .await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(
        v["artifact"]["capabilities"],
        json!({"db": {"version": "1.0"}}),
        "{v}"
    );
    assert_eq!(v["artifact"]["contract_version"], "clax@1.0", "{v}");
    // A version published before root contracts has no root to take.
    let (_, v) = publish_body(
        &ts,
        None,
        0,
        json!({"contract": "clax@1.0", "files": {"index.html": {"content": "<p>"}}}),
    )
    .await;
    let legacy = v["artifact"]["id"].as_str().unwrap().to_string();
    ts.store
        .make_legacy_for_test(&clax_core::ArtifactId::parse(&legacy).unwrap(), 1);
    let (s, v) = publish_body(
        &ts,
        Some(&legacy),
        1,
        json!({"capabilities": {"db": {"version": "1.0"}}, "files": {"index.html": {"content": "<p>2"}}}),
    )
    .await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (400, Some("invalid_manifest")),
        "{v}"
    );
}

#[tokio::test]
async fn a_capabilities_argument_alone_writes_clax_json() {
    let ts = TestServer::spawn().await;
    let caps = json!({"db": {}, "user": {"scopes": ["profile"]}});
    let (s, v) = publish_body(
        &ts,
        None,
        0,
        json!({"contract": "clax@1.0", "capabilities": caps, "files": {"index.html": {"content": "<p>"}}}),
    )
    .await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(file_paths(&v), ["clax.json", "index.html"]);
    let aid = v["artifact"]["id"].as_str().unwrap().to_string();
    let res = version_file(&ts, &aid, 1, "clax.json").await;
    assert_eq!(res.status(), 200);
    assert_eq!(
        res.bytes().await.unwrap().to_vec(),
        clax_core::manifest::render(&manifest(caps.clone()))
    );
    // A new argument rewrites it.
    let (s, v) = publish_body(
        &ts,
        Some(&aid),
        1,
        json!({"capabilities": {}, "files": {"index.html": {"content": "<p>2"}}}),
    )
    .await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(v["artifact"]["capabilities"], json!({}), "{v}");
    assert_eq!(
        version_file(&ts, &aid, 2, "clax.json")
            .await
            .bytes()
            .await
            .unwrap()
            .to_vec(),
        clax_core::manifest::render(&manifest(json!({})))
    );
}

#[tokio::test]
async fn clax_json_carries_forward_when_a_publish_names_neither() {
    let ts = TestServer::spawn().await;
    let (_, v) = publish_body(
        &ts,
        None,
        0,
        json!({"contract": "clax@1.0", "capabilities": {"db": {}}, "files": {"index.html": {"content": "<p>"}}}),
    )
    .await;
    let aid = v["artifact"]["id"].as_str().unwrap().to_string();
    let (s, v) = publish_body(
        &ts,
        Some(&aid),
        1,
        json!({"files": {"index.html": {"content": "<p>2"}}}),
    )
    .await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(file_paths(&v), ["clax.json", "index.html"]);
    assert_eq!(v["artifact"]["capabilities"], json!({"db": {}}), "{v}");
    assert_eq!(
        version_file(&ts, &aid, 2, "clax.json")
            .await
            .bytes()
            .await
            .unwrap()
            .to_vec(),
        clax_core::manifest::render(&manifest(json!({"db": {}})))
    );
    // A manifest that names no root contract has the carried one written
    // into it.
    let (s, v) = publish_body(
        &ts,
        Some(&aid),
        2,
        json!({"files": {"index.html": {"content": "<p>3"},
            "clax.json": {"content": "{\"capabilities\": {\"db\": {}}}"}}}),
    )
    .await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(
        version_file(&ts, &aid, 3, "clax.json")
            .await
            .bytes()
            .await
            .unwrap()
            .to_vec(),
        clax_core::manifest::render(&manifest(json!({"db": {}})))
    );
    // A capabilities argument alone is written into it with the carried root.
    let (s, v) = publish_body(
        &ts,
        Some(&aid),
        3,
        json!({"capabilities": {"user": {}}, "files": {"index.html": {"content": "<p>4"}}}),
    )
    .await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(v["artifact"]["capabilities"], json!({"user": {}}), "{v}");
    assert_eq!(
        version_file(&ts, &aid, 4, "clax.json")
            .await
            .bytes()
            .await
            .unwrap()
            .to_vec(),
        clax_core::manifest::render(&manifest(json!({"user": {}})))
    );
}

#[tokio::test]
async fn patch_cannot_change_a_declaration_clax_json_owns() {
    let ts = TestServer::spawn().await;
    let (_, v) = publish_body(
        &ts,
        None,
        0,
        json!({"contract": "clax@1.0", "capabilities": {"db": {}}, "files": {"index.html": {"content": "<p>"}}}),
    )
    .await;
    let aid = v["artifact"]["id"].as_str().unwrap().to_string();
    let res = patch(&ts, &aid, json!({"capabilities": {"user": {}}})).await;
    assert_eq!(res.status(), 400);
    let v: serde_json::Value = res.json().await.unwrap();
    assert_eq!(v["error"]["code"], "manifest_owned", "{v}");
    // The declaration in force is no change.
    let res = patch(&ts, &aid, json!({"capabilities": {"db": {}}})).await;
    assert_eq!(res.status(), 200);
    // Without clax.json (a version published before it), PATCH declares as
    // before.
    ts.store
        .make_legacy_for_test(&clax_core::ArtifactId::parse(&aid).unwrap(), 1);
    let res = patch(&ts, &aid, json!({"capabilities": {"user": {}}})).await;
    assert_eq!(res.status(), 200);
    let v: serde_json::Value = res.json().await.unwrap();
    assert_eq!(v["artifact"]["capabilities"], json!({"user": {}}), "{v}");
}

#[tokio::test]
async fn a_clax_json_from_before_manifests_owns_nothing() {
    let ts = TestServer::spawn().await;
    // A page's own clax.json, published before clax.json meant anything: no
    // write makes one now, so its bytes are put in the version's place.
    let (s, v) = publish_body(
        &ts,
        None,
        0,
        json!({"title": "Old", "files": {"index.html": {"content": "<p>1</p>"},
            "clax.json": {"content": "{\"contract\": \"clax@1.0\", \"capabilities\": {}}"}}}),
    )
    .await;
    assert_eq!(s, 201, "{v}");
    let aid = v["artifact"]["id"].as_str().unwrap().to_string();
    let id = clax_core::ArtifactId::parse(&aid).unwrap();
    ts.store
        .rewrite_manifest_for_test(&id, 1, br#"{"theme": "dark"}"#)
        .await;
    // PATCH declares as for a page without one.
    let res = patch(&ts, &aid, json!({"capabilities": {"db": {}}})).await;
    assert_eq!(res.status(), 200);
    // A publish naming neither carries it as it is, the page's own file.
    let (s, v) = publish_body(
        &ts,
        Some(&aid),
        1,
        json!({"files": {"index.html": {"content": "<p>2</p>"}}}),
    )
    .await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(
        version_file(&ts, &aid, 2, "clax.json")
            .await
            .bytes()
            .await
            .unwrap()
            .to_vec(),
        br#"{"theme": "dark"}"#
    );
    // Declaring writes over it.
    let (s, v) = publish_body(
        &ts,
        Some(&aid),
        2,
        json!({"contract": "clax@1.0", "capabilities": {"db": {}}, "files": {"index.html": {"content": "<p>3</p>"}}}),
    )
    .await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(
        version_file(&ts, &aid, 3, "clax.json")
            .await
            .bytes()
            .await
            .unwrap()
            .to_vec(),
        clax_core::manifest::render(&manifest(json!({"db": {}})))
    );
}
