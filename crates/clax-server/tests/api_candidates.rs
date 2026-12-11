//! Proposed versions over HTTP (`clax_server::candidates`,
//! `clax_store::candidates`;
//! docs/superpowers/specs/2026-12-03-proposed-versions-design.md): with no
//! check registered every update publishes as before; with a check due a
//! publish is a candidate, settled on the daemon's runtime and published
//! or refused; a publish waits for it or, with `Prefer: respond-async`,
//! answers with it at once; a candidate overtaken at acceptance is refused
//! a conflict; the read routes show it.

use clax_core::ArtifactId;
use clax_store::candidates::{CandidateState, CheckState};
use clax_testkit::TestServer;
use clax_testkit::checks::{FakeCheck, VERDICT};
use reqwest::Method;
use serde_json::{Value, json};

async fn send(r: reqwest::RequestBuilder) -> (u16, Value) {
    let res = r.send().await.unwrap();
    let status = res.status().as_u16();
    (status, res.json().await.unwrap_or(Value::Null))
}

fn code(v: &Value) -> &str {
    v["error"]["code"].as_str().unwrap_or_default()
}

/// Publishes a page and, when given, the verdict file over `if_version`
/// of `aid`, or creates the artifact (`aid` `None`), asking for an answer
/// at once when `at_once`.
async fn publish(
    ts: &TestServer,
    aid: Option<&str>,
    if_version: u32,
    page: &str,
    verdict: Option<&str>,
    at_once: bool,
) -> (u16, Value) {
    let mut files = json!({"index.html": {"content": page}});
    if let Some(v) = verdict {
        files[VERDICT] = json!({"content": v});
    }
    let (path, body) = match aid {
        None => (
            "/api/artifacts".to_string(),
            json!({"contract": "clax@1.0", "title": "Board", "files": files}),
        ),
        Some(a) => (
            format!("/api/artifacts/{a}/versions"),
            json!({"if_version": if_version, "files": files}),
        ),
    };
    let mut req = ts.authed(
        ts.client
            .request(Method::POST, format!("{}{path}", ts.base))
            .json(&body),
    );
    if at_once {
        req = req.header("prefer", "respond-async");
    }
    send(req).await
}

async fn get(ts: &TestServer, path: &str) -> (u16, Value) {
    send(ts.authed(ts.client.get(format!("{}{path}", ts.base)))).await
}

fn current(ts: &TestServer, aid: &str) -> u32 {
    ts.store
        .get_artifact(&ArtifactId::parse(aid).unwrap())
        .unwrap()
        .unwrap()
        .current_version
}

/// The kinds of the events recorded on `aid` after `seq`, in order.
fn kinds_after(ts: &TestServer, aid: &str, seq: i64) -> Vec<(String, Value)> {
    ts.store
        .events_after(seq, 1000)
        .unwrap()
        .into_iter()
        .filter(|r| r.ids.artifact.as_deref() == Some(aid))
        .map(|r| (r.kind, serde_json::from_str(&r.body).unwrap()))
        .collect()
}

fn last_seq(ts: &TestServer) -> i64 {
    ts.store
        .events_after(0, 100_000)
        .unwrap()
        .last()
        .map_or(0, |r| r.seq)
}

async fn board(ts: &TestServer) -> String {
    let (s, v) = publish(ts, None, 0, "<p>1", None, false).await;
    assert_eq!(s, 201, "{v}");
    v["artifact"]["id"].as_str().unwrap().to_string()
}

/// Waits until candidate `cid` is no longer checking.
async fn settled(ts: &TestServer, cid: &str) -> clax_store::candidates::Candidate {
    clax_testkit::until("the candidate settles", || async {
        ts.store
            .candidate(cid)
            .unwrap()
            .filter(|c| c.state != CandidateState::Checking)
    })
    .await
}

#[tokio::test]
async fn with_no_check_registered_an_update_publishes_as_before() {
    let ts = TestServer::spawn().await;
    let aid = board(&ts).await;
    let before = last_seq(&ts);
    let (s, v) = publish(&ts, Some(&aid), 1, "<p>2", Some("fail"), false).await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(v["version"]["n"], 2);
    assert!(v.get("candidate").is_none(), "{v}");
    let kinds: Vec<String> = kinds_after(&ts, &aid, before)
        .into_iter()
        .map(|(k, _)| k)
        .collect();
    assert_eq!(kinds, ["version.publish"]);
    let (s, list) = get(&ts, &format!("/api/artifacts/{aid}/candidates")).await;
    assert_eq!((s, list["candidates"].clone()), (200, json!([])), "{list}");
}

#[tokio::test]
async fn an_update_a_check_passes_waits_and_publishes_its_candidate() {
    let ts = TestServer::spawn().await;
    let check = FakeCheck::register(&ts.store);
    let aid = board(&ts).await;
    let before = last_seq(&ts);
    let (s, v) = publish(&ts, Some(&aid), 1, "<p>2", Some("pass"), false).await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(v["version"]["n"], 2, "{v}");
    assert_eq!(v["candidate"]["state"], "published", "{v}");
    assert_eq!(check.runs(), ["pass"]);
    let cid = v["candidate"]["id"].as_str().unwrap();
    let kinds: Vec<String> = kinds_after(&ts, &aid, before)
        .into_iter()
        .map(|(k, _)| k)
        .collect();
    assert_eq!(
        kinds,
        [
            "version.propose",
            "check.start",
            "check.result",
            "version.publish"
        ]
    );
    // Its files are read from the version it became.
    let res = ts
        .authed(ts.client.get(format!(
            "{}/api/artifacts/{aid}/candidates/{cid}/files/index.html",
            ts.base
        )))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(res.text().await.unwrap(), "<p>2");
    let (s, c) = get(&ts, &format!("/api/artifacts/{aid}/candidates/{cid}")).await;
    assert_eq!(s, 200, "{c}");
    assert_eq!(c["candidate"]["checks"][0]["name"], "fake:verdict");
    assert_eq!(c["candidate"]["checks"][0]["state"], "passed");
    assert_eq!(c["candidate"]["checks"][0]["detail"]["said"], "pass");
    assert_eq!(c["candidate"]["checks_done"], 1);
}

#[tokio::test]
async fn a_failed_or_inconclusive_check_refuses_the_publish_and_keeps_the_version() {
    let ts = TestServer::spawn().await;
    FakeCheck::register(&ts.store);
    let aid = board(&ts).await;
    for (verdict, want) in [("fail", "check_failed"), ("unsure", "check_inconclusive")] {
        let (s, v) = publish(&ts, Some(&aid), 1, "<p>2", Some(verdict), false).await;
        assert_eq!((s, code(&v)), (400, want), "{v}");
        assert!(
            v["error"]["message"]
                .as_str()
                .unwrap()
                .contains("fake:verdict"),
            "{v}"
        );
        assert_eq!(current(&ts, &aid), 1);
    }
    // The version menu lists both refused ones, newest first, with the
    // check that refused each.
    let (s, list) = get(&ts, &format!("/api/artifacts/{aid}/candidates?kept=true")).await;
    assert_eq!(s, 200, "{list}");
    let reasons: Vec<&str> = list["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["reason"].as_str().unwrap())
        .collect();
    assert_eq!(reasons, ["check_inconclusive", "check_failed"]);
    assert_eq!(list["candidates"][0]["refused_by"], "fake:verdict");
    assert_eq!(list["candidates"][0]["files_kept"], true);
}

#[tokio::test]
async fn a_slow_check_is_settled_after_an_answer_at_once() {
    let ts = TestServer::spawn().await;
    let check = FakeCheck::register(&ts.store);
    let aid = board(&ts).await;
    let (s, v) = publish(&ts, Some(&aid), 1, "<p>2", Some("slow"), true).await;
    assert_eq!(s, 202, "{v}");
    assert_eq!(v["candidate"]["base"], 1);
    assert_eq!(v["candidate"]["state"], "checking");
    let cid = v["candidate"]["id"].as_str().unwrap().to_string();
    // It is checking, its check running, and the current version stands.
    clax_testkit::until("its check runs", || async {
        (ts.store.candidate_checks(&cid).unwrap()[0].state == CheckState::Running).then_some(())
    })
    .await;
    assert_eq!(current(&ts, &aid), 1);
    let (_, list) = get(&ts, &format!("/api/artifacts/{aid}/candidates?kept=true")).await;
    assert_eq!(list["candidates"][0]["state"], "checking", "{list}");
    assert_eq!(list["candidates"][0]["checks_done"], 0);
    check.release();
    let cand = settled(&ts, &cid).await;
    assert_eq!(
        (cand.state, cand.version_n),
        (CandidateState::Published, Some(2))
    );
    assert_eq!(current(&ts, &aid), 2);
}

#[tokio::test]
async fn a_candidate_overtaken_by_another_update_is_refused_a_conflict() {
    let ts = TestServer::spawn().await;
    let check = FakeCheck::register(&ts.store);
    let aid = board(&ts).await;
    let (s, v) = publish(&ts, Some(&aid), 1, "<p>slow", Some("slow"), true).await;
    assert_eq!(s, 202, "{v}");
    let cid = v["candidate"]["id"].as_str().unwrap().to_string();
    // An update with nothing to check, on the same base, lands first.
    let (s, v) = publish(&ts, Some(&aid), 1, "<p>other", None, false).await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(v["version"]["n"], 2);
    check.release();
    let cand = settled(&ts, &cid).await;
    assert_eq!(cand.state, CandidateState::Refused);
    assert_eq!(cand.reason.as_deref(), Some("conflict"));
    assert_eq!(current(&ts, &aid), 2);
}

#[tokio::test]
async fn a_publish_that_waits_answers_a_slow_candidate_once_it_settles() {
    let ts = TestServer::spawn().await;
    let check = FakeCheck::register(&ts.store);
    let aid = board(&ts).await;
    let req = ts.authed(
        ts.client
            .post(format!("{}/api/artifacts/{aid}/versions", ts.base))
            .json(&json!({"if_version": 1, "files": {
                "index.html": {"content": "<p>2"}, VERDICT: {"content": "slow"},
            }})),
    );
    let waiting = tokio::spawn(send(req));
    let id = ArtifactId::parse(&aid).unwrap();
    clax_testkit::until("the publish is proposed", || async {
        (!ts.store.candidates_of(&id).unwrap().is_empty()).then_some(())
    })
    .await;
    check.release();
    let (s, v) = waiting.await.unwrap();
    assert_eq!(s, 201, "{v}");
    assert_eq!(v["version"]["n"], 2);
    assert_eq!(v["candidate"]["state"], "published");
}
