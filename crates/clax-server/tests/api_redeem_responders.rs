//! `POST /api/queues/<qid>/responders/redeem`: the owner's agent sets a
//! queue's responders, a person-only change, only on a chitin intent the
//! owner approved for exactly that queue and those responders. A fake
//! chitin stands in for `chitin verify`; it keeps its arguments and the
//! request bytes it was handed beside it, and answers what `verdict` says.
use clax_testkit::TestServer;
use reqwest::Method;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;

const INTENT: &str = "0a1b2c3d4e5f";
const PUBKEY: &str = "MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEexampleexampleexampleexample==";

/// A chitin whose `verify` records its arguments, copies the request file
/// it is pointed at, counts its runs, and exits 0 unless `verdict` holds 1.
const FAKE_CHITIN: &str = r#"#!/bin/sh
d=$(dirname "$0")
printf '%s\n' "$@" > "$d/args"
echo run >> "$d/runs"
case "$1" in
  verify)
    while [ $# -gt 0 ]; do
      if [ "$1" = "--request-file" ]; then cp "$2" "$d/request.seen"; fi
      shift
    done
    if [ "$(cat "$d/verdict" 2>/dev/null)" = "1" ]; then
      echo "error: approval nonce already used" >&2; exit 1
    fi
    echo '{"ok":true}' ;;
  *) exit 2 ;;
esac
"#;

struct World {
    ts: TestServer,
    owner: String,
    sam_client: clax_testkit::TestClient,
    qid: String,
}

async fn world(dir: &Path, pubkey: Option<&str>) -> World {
    let bin = clax_fake_exe::install(&dir.join("chitin"), FAKE_CHITIN);
    let sign = Arc::new(clax_core::config::SignConfig {
        chitin: bin.to_string_lossy().into_owned(),
        as_title: "bobby".into(),
        state_dir: None,
        confirm_to: None,
        pubkey: pubkey.map(str::to_string),
    });
    let ts = TestServer::spawn_on("0.0.0.0".parse().unwrap(), move |s| {
        s.sign = Some(sign);
    })
    .await;
    let sam_client = ts.connect_person("Sam", "clax:collaborator").await;
    let owner = ts.owner_cookie();
    let r = ts
        .client
        .post(format!("{}/api/queues", ts.base))
        .header("cookie", &owner)
        .json(&json!({"name": "Probe", "origins": ["https://app.example.com"]}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 201);
    let v: Value = r.json().await.unwrap();
    let qid = v["queue"]["id"].as_str().unwrap().to_string();
    World {
        ts,
        owner,
        sam_client,
        qid,
    }
}

fn responders() -> Value {
    json!([{"kind": "agent", "name": "work-queue-agent", "escalate_after_secs": 3600}])
}

fn request(qid: &str) -> String {
    serde_json::to_string(&json!({
        "action": "queue.responders.put",
        "queue_id": qid,
        "responders": responders(),
    }))
    .unwrap()
}

/// The owner's agent redeems with `request` for queue `qid`.
async fn redeem(w: &World, qid: &str, request: &str) -> (u16, Value) {
    let r =
        w.ts.authed(
            w.ts.client
                .post(format!("{}/api/queues/{qid}/responders/redeem", w.ts.base)),
        )
        .header("x-clax-channel", "agent")
        .json(&json!({"intent": INTENT, "requester": "work-desktop", "request": request}))
        .send()
        .await
        .unwrap();
    let s = r.status().as_u16();
    (s, r.json().await.unwrap_or(Value::Null))
}

fn code(v: &Value) -> &str {
    v["error"]["code"].as_str().unwrap_or_default()
}

fn runs(dir: &Path) -> usize {
    std::fs::read_to_string(dir.join("runs"))
        .unwrap_or_default()
        .lines()
        .count()
}

async fn responders_now(w: &World) -> Value {
    let r =
        w.ts.client
            .get(format!("{}/api/queues/{}/responders", w.ts.base, w.qid))
            .header("cookie", &w.owner)
            .send()
            .await
            .unwrap();
    let v: Value = r.json().await.unwrap();
    v["responders"].clone()
}

fn redeemed_records(ts: &TestServer) -> Vec<String> {
    ts.store
        .events_after(0, 10_000)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == "queue.update" && e.body.contains(INTENT))
        .map(|e| e.body)
        .collect()
}

#[tokio::test]
async fn a_verified_intent_sets_the_responders_once_and_is_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let w = world(dir.path(), Some(PUBKEY)).await;
    let req = request(&w.qid);
    let (s, v) = redeem(&w, &w.qid, &req).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["intent"], INTENT);
    assert_eq!(responders_now(&w).await, responders());

    // chitin verified exactly the job, requester and bytes, with the pin.
    let args: Vec<String> = std::fs::read_to_string(dir.path().join("args"))
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect();
    let file = args[args.iter().position(|a| a == "--request-file").unwrap() + 1].clone();
    let want: Vec<String> = [
        "verify",
        INTENT,
        "--as",
        "bobby",
        "--job",
        "clax.queue.responders",
        "--requester",
        "work-desktop",
        "--request-file",
        &file,
        "--json",
        "--pubkey",
        PUBKEY,
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    assert_eq!(args, want);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("request.seen")).unwrap(),
        req
    );
    assert!(!Path::new(&file).exists(), "the request file is removed");

    let recs = redeemed_records(&w.ts);
    assert_eq!(recs.len(), 1, "{recs:?}");
    assert!(
        recs[0].contains("\"requester\":\"work-desktop\""),
        "{}",
        recs[0]
    );

    // The same intent again: refused here, before chitin runs.
    let before = runs(dir.path());
    let (s, v) = redeem(&w, &w.qid, &req).await;
    assert_eq!((s, code(&v)), (400, "intent_used"), "{v}");
    assert_eq!(runs(dir.path()), before);
}

#[tokio::test]
async fn an_intent_chitin_refuses_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let w = world(dir.path(), None).await;
    std::fs::write(dir.path().join("verdict"), "1").unwrap();
    let (s, v) = redeem(&w, &w.qid, &request(&w.qid)).await;
    assert_eq!((s, code(&v)), (403, "intent_refused"), "{v}");
    assert!(
        v["error"]["message"]
            .as_str()
            .unwrap()
            .contains("already used"),
        "{v}"
    );
    assert_eq!(responders_now(&w).await, json!([]));
    assert!(redeemed_records(&w.ts).is_empty());
    // No pin configured: none passed.
    let args = std::fs::read_to_string(dir.path().join("args")).unwrap();
    assert!(!args.contains("--pubkey"), "{args}");
}

#[tokio::test]
async fn a_request_for_another_queue_or_action_is_refused_before_chitin_runs() {
    let dir = tempfile::tempdir().unwrap();
    let w = world(dir.path(), None).await;
    let other = request("01OTHERQUEUE0000000000000");
    let (s, v) = redeem(&w, &w.qid, &other).await;
    assert_eq!((s, code(&v)), (400, "invalid_request"), "{v}");
    let wrong = serde_json::to_string(&json!({
        "action": "queue.delete", "queue_id": w.qid, "responders": responders(),
    }))
    .unwrap();
    let (s, v) = redeem(&w, &w.qid, &wrong).await;
    assert_eq!((s, code(&v)), (400, "invalid_request"), "{v}");
    let bad = serde_json::to_string(&json!({
        "action": "queue.responders.put", "queue_id": w.qid,
        "responders": [{"kind": "agent", "name": "a", "escalate_after_secs": 5}],
    }))
    .unwrap();
    let (s, v) = redeem(&w, &w.qid, &bad).await;
    assert_eq!((s, code(&v)), (400, "invalid_responders"), "{v}");
    assert_eq!(
        runs(dir.path()),
        0,
        "no nonce is spent on a refused request"
    );
    assert_eq!(responders_now(&w).await, json!([]));
}

#[tokio::test]
async fn only_the_daemon_token_redeems() {
    let dir = tempfile::tempdir().unwrap();
    let w = world(dir.path(), None).await;
    let body = json!({"intent": INTENT, "requester": "work-desktop", "request": request(&w.qid)});
    let path = format!("/api/queues/{}/responders/redeem", w.qid);
    // A person's agent.
    let r = w
        .sam_client
        .agent("POST", &path, None, Some(body.clone()))
        .await;
    assert_eq!(r.status(), 403);
    // The owner's browser, without the token.
    let r =
        w.ts.client
            .request(Method::POST, format!("{}{path}", w.ts.base))
            .header("cookie", &w.owner)
            .header("sec-fetch-site", "same-origin")
            .json(&body)
            .send()
            .await
            .unwrap();
    let s = r.status().as_u16();
    let v: Value = r.json().await.unwrap();
    assert_eq!((s, code(&v)), (403, "token_required"), "{v}");
    assert_eq!(runs(dir.path()), 0);
}

#[tokio::test]
async fn without_sign_the_route_is_not_found() {
    let ts = TestServer::spawn().await;
    let r = ts
        .authed(ts.client.post(format!(
            "{}/api/queues/01ANYQUEUE00000000000000000/responders/redeem",
            ts.base
        )))
        .json(&json!({"intent": INTENT, "requester": "work-desktop", "request": "{}"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 404);
}
