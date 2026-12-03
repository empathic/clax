//! Where a page's `sample()` gets its model key on a person's own Clax:
//! the variable `[sample] api_key_env` names when it holds one, else the
//! key ClaxBot's runs take (the owner's own key stored in Settings, the
//! instance key from `[bot] api_key_env`'s variable, the stored instance
//! key), sent to ClaxBot's base URL and read on every call. A hosted
//! daemon keeps sampling off whatever key is stored.

use clax_core::audit::AuditCtx;
use clax_core::config::SampleConfig;
use clax_sample::Sampler;
use clax_sample::sse::SseParser;
use clax_store::bot_settings::Setting;
use clax_store::secrets::SecretSlot;
use clax_testkit::fake_messages::{FakeMessages, Turn};
use clax_testkit::{TestServer, within};
use serde_json::{Value, json};
use std::sync::Arc;

const STORED: &str = "sk-ant-api03-STOREDKEYFORTESTS-wxyz";
const OWN: &str = "sk-ant-api03-OWNKEYFORTESTS-wxyz";
const ENV: &str = "sk-ant-api03-ENVKEYFORTESTS-wxyz";

/// The viewer cookie of the owner's browser (a cookie is read only when
/// its value is a ULID).
const OWNER_BROWSER: &str = "01ARZ3NDEKTSV4RRFFQ69G5FAV";

/// `[sample]` sending to `base`, its key read through `env`.
fn sampler(base: &str, env: Option<&'static str>) -> Arc<Sampler> {
    let cfg = SampleConfig {
        base_url: base.to_string(),
        ..SampleConfig::default()
    };
    Arc::new(Sampler::from_config(&cfg, move |_| env.map(str::to_string)))
}

/// A daemon sampling with `sample`, ClaxBot's base URL `bot_base`.
async fn daemon(sample: Arc<Sampler>, bot_base: &str) -> TestServer {
    let ts = TestServer::spawn_with(move |st| st.sample = sample).await;
    ts.store
        .set_bot_settings(
            &AuditCtx::DAEMON,
            &[(Setting::BaseUrl, Some(json!(bot_base)))],
        )
        .unwrap();
    ts
}

/// `method` on `path` as the owner's browser in Clax: the status.
async fn as_owner(
    ts: &TestServer,
    method: reqwest::Method,
    path: &str,
    body: Option<Value>,
) -> u16 {
    let mut req = ts
        .client
        .request(method, format!("{}{path}", ts.base))
        .header("cookie", ts.owner_cookie());
    if let Some(b) = body {
        req = req.json(&b);
    }
    req.send().await.unwrap().status().as_u16()
}

/// Stores the instance key through Settings.
async fn store_key(ts: &TestServer) {
    let s = as_owner(
        ts,
        reqwest::Method::PUT,
        "/api/admin/provider/key",
        Some(json!({"key": STORED})),
    )
    .await;
    assert_eq!(s, 200);
}

/// Removes the stored instance key through Settings.
async fn remove_key(ts: &TestServer) {
    let s = as_owner(ts, reqwest::Method::DELETE, "/api/admin/provider/key", None).await;
    assert_eq!(s, 200);
}

/// A new artifact declaring `sample`, approved, with the owner's grant.
async fn artifact(ts: &TestServer) -> String {
    let res = ts
        .post_json("/api/artifacts", json!({"title": "Ask", "capabilities": {"sample": {}}, "files": {"index.html": {"content": "<p>", "encoding": "utf8"}}}))
        .await;
    assert_eq!(res.status(), 201);
    let aid = res.json::<Value>().await.unwrap()["artifact"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    ts.approve(&aid).await;
    let res = ts
        .authed(
            ts.client
                .put(format!("{}/api/artifacts/{aid}/sample-grant", ts.base)),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    aid
}

/// `GET /api/artifacts/{aid}/sample` with the token, as text.
async fn status_text(ts: &TestServer, aid: &str) -> String {
    ts.get_authed(&format!("/api/artifacts/{aid}/sample"))
        .await
        .text()
        .await
        .unwrap()
}

async fn status(ts: &TestServer, aid: &str) -> Value {
    serde_json::from_str(&status_text(ts, aid).await).unwrap()
}

/// One call as the owner's browser asking `input`, uncached: its frames
/// up to `done` or `error`, or the refusal's status and body.
async fn call(
    ts: &TestServer,
    aid: &str,
    input: &str,
) -> Result<Vec<(String, Value)>, (u16, Value)> {
    use futures::StreamExt;
    let res = ts
        .authed(
            ts.client
                .post(format!("{}/api/artifacts/{aid}/sample", ts.base)),
        )
        .header("cookie", format!("clax_viewer={OWNER_BROWSER}"))
        .json(&json!({"input": input, "cache": false}))
        .send()
        .await
        .unwrap();
    if !res.status().is_success() {
        let s = res.status().as_u16();
        return Err((s, res.json().await.unwrap_or(Value::Null)));
    }
    let mut body = Box::pin(res.bytes_stream());
    let mut parser = SseParser::default();
    let mut out = Vec::new();
    loop {
        let chunk = within("the call's next frame", body.next())
            .await
            .expect("open")
            .unwrap();
        for e in parser.push(&chunk) {
            let end = e.event == "done" || e.event == "error";
            out.push((e.event, serde_json::from_str(&e.data).unwrap()));
            if end {
                return Ok(out);
            }
        }
    }
}

fn text_of(frames: &[(String, Value)]) -> String {
    frames
        .iter()
        .filter(|(n, _)| n == "text")
        .map(|(_, d)| d["delta"].as_str().unwrap())
        .collect()
}

/// Today's spend of `aid`, in dollars.
async fn spent(ts: &TestServer, aid: &str) -> f64 {
    let v: Value = ts
        .get_authed(&format!("/api/artifacts/{aid}/sample-grant"))
        .await
        .json()
        .await
        .unwrap();
    v["spent_today_usd"].as_f64().unwrap()
}

fn disabled(r: Result<Vec<(String, Value)>, (u16, Value)>) {
    let (code, e) = r.expect_err("refused");
    assert_eq!(
        (code, e["error"]["code"].clone()),
        (403, json!("sampling_disabled")),
        "{e}"
    );
}

#[tokio::test]
async fn a_key_stored_in_settings_turns_sample_on_without_an_env_key() {
    let fake = FakeMessages::start(vec![Turn::text("From the stored key.")]).await;
    let unused = FakeMessages::start(vec![]).await;
    let ts = daemon(sampler(&unused.base, None), &fake.base).await;
    let aid = artifact(&ts).await;
    assert_eq!(status(&ts, &aid).await["available"], false);
    disabled(call(&ts, &aid, "q").await);
    // What ClaxBot tells a run (`clax_bot::prompt::Here`) follows the route.
    assert!(!ts.store.sample_served());

    store_key(&ts).await;
    assert!(ts.store.sample_served());
    let text = status_text(&ts, &aid).await;
    assert!(!text.contains(STORED), "{text}");
    let v: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        (v["available"].clone(), v["provider"].clone()),
        (json!(true), json!("anthropic")),
        "{v}"
    );
    assert_eq!(v["limits"]["images"]["maxCount"], 5, "{v}");
    let daemon: Value = ts.get_authed("/api/sample").await.json().await.unwrap();
    assert_eq!(
        (daemon["available"].clone(), daemon["reason"].clone()),
        (json!(true), Value::Null),
        "{daemon}"
    );

    let frames = call(&ts, &aid, "q").await.expect("a stream");
    assert_eq!(text_of(&frames), "From the stored key.", "{frames:?}");
    assert_eq!(fake.requests().len(), 1);
    assert!(unused.requests().is_empty());
    // The call is `[sample]`'s: its model, and its spend against the daily cap.
    assert_eq!(
        fake.requests()[0]["model"],
        clax_core::config::SampleModels::default().default
    );
    assert!(spent(&ts, &aid).await > 0.0);
}

#[tokio::test]
async fn removing_the_stored_key_turns_sample_off_without_a_restart() {
    let fake = FakeMessages::start(vec![Turn::text("Own key.")]).await;
    let unused = FakeMessages::start(vec![]).await;
    let ts = daemon(sampler(&unused.base, None), &fake.base).await;
    let aid = artifact(&ts).await;
    store_key(&ts).await;
    assert_eq!(status(&ts, &aid).await["available"], true);
    remove_key(&ts).await;
    assert_eq!(status(&ts, &aid).await["available"], false);
    disabled(call(&ts, &aid, "q").await);
    let daemon: Value = ts.get_authed("/api/sample").await.json().await.unwrap();
    assert_eq!(daemon["reason"], "no_key", "{daemon}");

    // The owner's own key, stored in Settings, counts the same.
    let s = as_owner(
        &ts,
        reqwest::Method::PUT,
        "/api/me/bot/key",
        Some(json!({"key": OWN})),
    )
    .await;
    assert_eq!(s, 200);
    assert_eq!(status(&ts, &aid).await["available"], true);
    let frames = call(&ts, &aid, "q").await.expect("a stream");
    assert_eq!(text_of(&frames), "Own key.");
    let s = as_owner(&ts, reqwest::Method::DELETE, "/api/me/bot/key", None).await;
    assert_eq!(s, 200);
    assert_eq!(status(&ts, &aid).await["available"], false);
    disabled(call(&ts, &aid, "q").await);
    assert_eq!(fake.requests().len(), 1);
}

#[tokio::test]
async fn an_env_key_alone_samples_as_before() {
    let fake = FakeMessages::start(vec![Turn::text("From the env key.")]).await;
    let bot = FakeMessages::start(vec![]).await;
    let ts = daemon(sampler(&fake.base, Some(ENV)), &bot.base).await;
    let aid = artifact(&ts).await;
    let text = status_text(&ts, &aid).await;
    assert!(!text.contains(ENV), "{text}");
    assert_eq!(
        serde_json::from_str::<Value>(&text).unwrap()["available"],
        true
    );
    let frames = call(&ts, &aid, "q").await.expect("a stream");
    assert_eq!(text_of(&frames), "From the env key.");
    assert_eq!(fake.requests().len(), 1);
    assert!(bot.requests().is_empty());
}

#[tokio::test]
async fn the_sample_variable_wins_over_a_stored_key() {
    let env = FakeMessages::start(vec![Turn::text("From the env key.")]).await;
    let bot = FakeMessages::start(vec![]).await;
    let ts = daemon(sampler(&env.base, Some(ENV)), &bot.base).await;
    let aid = artifact(&ts).await;
    store_key(&ts).await;
    let s = as_owner(
        &ts,
        reqwest::Method::PUT,
        "/api/me/bot/key",
        Some(json!({"key": OWN})),
    )
    .await;
    assert_eq!(s, 200);
    let frames = call(&ts, &aid, "q").await.expect("a stream");
    assert_eq!(text_of(&frames), "From the env key.");
    assert_eq!(env.requests().len(), 1);
    assert!(bot.requests().is_empty());
}

#[tokio::test]
async fn only_the_owners_browser_spends_a_stored_key() {
    let fake = FakeMessages::start(vec![]).await;
    let ts = daemon(sampler(&fake.base, None), &fake.base).await;
    let aid = artifact(&ts).await;
    store_key(&ts).await;
    let url = format!("{}/api/artifacts/{aid}/sample", ts.base);
    // A LAN viewer: a cookie, no token.
    let lan = ts.viewer(Some("Ben")).await;
    let res = ts
        .client
        .post(&url)
        .header("cookie", format!("clax_viewer={}", lan.cookie))
        .json(&json!({"input": "q"}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 401);
    // An agent or a script: the token, no browser.
    let res = ts
        .authed(ts.client.post(&url))
        .json(&json!({"input": "q"}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 403);
    assert_eq!(
        res.json::<Value>().await.unwrap()["error"]["code"],
        "forbidden"
    );
    // The status a caller without the token reads says nothing is available.
    let v: Value = ts
        .get(&format!("/api/artifacts/{aid}/sample"))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(v["available"], false, "{v}");
    assert!(fake.requests().is_empty());
}

#[tokio::test]
async fn a_hosted_daemon_never_samples_on_a_stored_key() {
    let fake = FakeMessages::start(vec![]).await;
    let clock = Arc::new(clax_core::working::ManualClock::at("2026-10-12T10:00:00Z"));
    let sample = sampler(&fake.base, None);
    let ts = TestServer::spawn_hosted_with(clock, None, move |st| st.sample = sample).await;
    let kek = ts.state.bot.kek.as_ref().expect("a hosted daemon's KEK");
    ts.store
        .set_secret(&AuditCtx::DAEMON, kek, &SecretSlot::Instance, STORED)
        .unwrap();
    assert!(!ts.store.sample_served());
    let v: Value = ts.get_authed("/api/sample").await.json().await.unwrap();
    assert_eq!(
        (v["available"].clone(), v["reason"].clone()),
        (json!(false), json!("no_key")),
        "{v}"
    );
    assert!(fake.requests().is_empty());
}
