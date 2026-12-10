//! Proposed versions (`clax_server::candidates`, `clax_store::candidates`;
//! docs/superpowers/specs/2026-12-03-proposed-versions-design.md): a
//! publish whose packs have cases to run is a candidate, checked against
//! its branch and then published or refused; one with nothing to check
//! publishes as before; two candidates on one base race, and the second
//! is refused a conflict; a candidate left checking by a process that
//! stopped is settled by the next.

use clax_core::ArtifactId;
use clax_core::audit::AuditCtx;
use clax_server::pack_tests::SandboxTests;
use clax_store::candidates::{CandidateState, CheckState};
use clax_testkit::TestServer;
use clax_testkit::fake_messages::{FakeMessages, Turn};
use clax_testkit::hosted::Hosted;
use clax_testkit::packs::{BOARD, board_files};
use reqwest::Method;
use serde_json::{Value, json};
use std::sync::Arc;

async fn send(r: reqwest::RequestBuilder) -> (u16, Value) {
    let res = r.send().await.unwrap();
    let status = res.status().as_u16();
    (status, res.json().await.unwrap_or(Value::Null))
}

fn code(v: &Value) -> &str {
    v["error"]["code"].as_str().unwrap_or_default()
}

/// The board clax's `lib.js` with a comment: another hash, the same
/// behaviour, so its cases run again.
fn commented_library(note: &str) -> String {
    let text = BOARD
        .iter()
        .find(|(p, _)| *p == "packs/board/lib.js")
        .unwrap()
        .1;
    format!("// {note}\n{text}")
}

/// The board clax's `move-to-doing` case expecting the card in `Done`:
/// it fails.
fn broken_case() -> String {
    let text = BOARD
        .iter()
        .find(|(p, _)| *p == "packs/board/cases/move-to-doing.json")
        .unwrap()
        .1;
    text.replacen(
        r#""result": { "id": "c1", "title": "Write the spec", "column": "Doing" }"#,
        r#""result": { "id": "c1", "title": "Write the spec", "column": "Done" }"#,
        1,
    )
}

/// The board clax, its page `page`, `edits` made: created (`aid` `None`)
/// or published over `if_version`, asking for an answer at once when
/// `at_once`.
async fn publish(
    ts: &TestServer,
    aid: Option<&str>,
    if_version: u32,
    page: &str,
    edits: &[(&str, Option<&str>)],
    at_once: bool,
) -> (u16, Value) {
    let mut files = board_files(edits);
    files["index.html"] = json!({ "content": page });
    let (path, body) = match aid {
        None => (
            "/api/artifacts".to_string(),
            json!({"title": "Board", "files": files}),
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

/// The page of candidate `cid`'s branch, while its branch is kept.
async fn kept(ts: &TestServer, id: &ArtifactId, cid: &str) -> Option<Vec<u8>> {
    ts.store
        .content()
        .read_branch_file(id, cid, "index.html")
        .await
        .unwrap()
}

fn last_seq(ts: &TestServer) -> i64 {
    ts.store
        .events_after(0, 100_000)
        .unwrap()
        .last()
        .map_or(0, |r| r.seq)
}

/// A daemon whose candidates are left checking: nothing settles them
/// until the test does.
fn hold_candidates(ts: &TestServer) {
    ts.store
        .set_candidate_runner(Arc::new(|_: &ArtifactId, _: &str| {}));
}

/// The board, created (its first version checked in one step).
async fn board(ts: &TestServer) -> String {
    let (s, v) = publish(ts, None, 0, "<p>1", &[], false).await;
    assert_eq!(s, 201, "{v}");
    v["artifact"]["id"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn a_changed_pack_is_proposed_checked_and_published() {
    let ts = TestServer::spawn().await;
    let aid = board(&ts).await;
    let before = last_seq(&ts);
    let lib = commented_library("one");
    let (s, v) = publish(
        &ts,
        Some(&aid),
        1,
        "<p>2",
        &[("packs/board/lib.js", Some(&lib))],
        false,
    )
    .await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(v["version"]["n"], 2, "{v}");
    assert_eq!(v["candidate"]["state"], "published", "{v}");
    let cid = v["candidate"]["id"].as_str().unwrap();
    let cand = ts.store.candidate(cid).unwrap().unwrap();
    assert_eq!(
        (cand.state, cand.version_n),
        (CandidateState::Published, Some(2))
    );
    let checks = ts.store.candidate_checks(cid).unwrap();
    assert_eq!(checks.len(), 1);
    assert_eq!(
        (
            &checks[0].name[..],
            checks[0].state,
            checks[0].passed,
            checks[0].total
        ),
        ("cases:board", CheckState::Passed, Some(2), Some(2))
    );
    let ev = kinds_after(&ts, &aid, before);
    let kinds: Vec<&str> = ev.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(
        kinds,
        [
            "version.propose",
            "check.start",
            "check.result",
            "version.publish"
        ]
    );
    assert_eq!(ev[3].1["candidate"], cid);
    assert_eq!(ev[0].1["base"], 1);
    // Its branch went with its acceptance.
    let id = ArtifactId::parse(&aid).unwrap();
    assert!(kept(&ts, &id, cid).await.is_none());
    // Its files are read from the version it became.
    let res = ts
        .authed(ts.client.get(format!(
            "{}/api/artifacts/{aid}/candidates/{cid}/files/packs/board/lib.js",
            ts.base
        )))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    assert!(res.text().await.unwrap().starts_with("// one"));
}

#[tokio::test]
async fn a_failing_case_refuses_the_candidate_and_makes_no_version() {
    let ts = TestServer::spawn().await;
    let aid = board(&ts).await;
    let before = last_seq(&ts);
    let broken = broken_case();
    let (s, v) = publish(
        &ts,
        Some(&aid),
        1,
        "<p>2",
        &[("packs/board/cases/move-to-doing.json", Some(&broken))],
        false,
    )
    .await;
    // The answer a publish gave before candidates.
    assert_eq!((s, code(&v)), (400, "tests_failed"), "{v}");
    assert_eq!(
        v["error"]["message"],
        "packs/board: 1 of 2 tests failed (move-to-doing)"
    );
    assert_eq!(v["error"]["packs"][0]["cases"][0]["name"], "move-to-doing");
    assert_eq!(current(&ts, &aid), 1);
    let id = ArtifactId::parse(&aid).unwrap();
    let cand = ts.store.candidates_of(&id).unwrap().remove(0);
    assert_eq!(cand.state, CandidateState::Refused);
    assert_eq!(cand.reason.as_deref(), Some("tests_failed"));
    assert!(cand.version_n.is_none());
    assert_eq!(
        cand.detail.as_ref().unwrap()["packs"][0]["cases"][0]["name"],
        "move-to-doing"
    );
    let ev = kinds_after(&ts, &aid, before);
    let kinds: Vec<&str> = ev.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(
        kinds,
        [
            "version.propose",
            "check.start",
            "check.result",
            "version.refuse"
        ]
    );
    assert_eq!(ev[2].1["outcome"], "failed");
    assert_eq!(
        ev[2].1["failing"],
        json!([{"name": "move-to-doing", "code": "failed"}])
    );
    assert_eq!(ev[3].1["reason"], "tests_failed");
    // The refused candidate's branch is kept, its files readable.
    assert!(kept(&ts, &id, &cand.id).await.is_some());
    // A refused publish keeps the same files refused at once: the kept
    // failed result answers with no candidate.
    let seq = last_seq(&ts);
    let (s, v) = publish(
        &ts,
        Some(&aid),
        1,
        "<p>3",
        &[("packs/board/cases/move-to-doing.json", Some(&broken))],
        false,
    )
    .await;
    assert_eq!((s, code(&v)), (400, "tests_failed"), "{v}");
    assert!(kinds_after(&ts, &aid, seq).is_empty());
}

#[tokio::test]
async fn a_version_with_nothing_to_check_publishes_as_before() {
    let ts = TestServer::spawn().await;
    let aid = board(&ts).await;
    let before = last_seq(&ts);
    let (s, v) = publish(&ts, Some(&aid), 1, "<p>2", &[], false).await;
    assert_eq!(s, 201, "{v}");
    assert!(v.get("candidate").is_none(), "{v}");
    let kinds: Vec<String> = kinds_after(&ts, &aid, before)
        .into_iter()
        .map(|(k, _)| k)
        .collect();
    assert_eq!(kinds, ["version.publish"]);
    let id = ArtifactId::parse(&aid).unwrap();
    assert!(ts.store.candidates_of(&id).unwrap().is_empty());
}

#[tokio::test]
async fn an_answer_at_once_names_the_candidate_and_it_settles_after() {
    let ts = TestServer::spawn().await;
    let aid = board(&ts).await;
    let lib = commented_library("two");
    let (s, v) = publish(
        &ts,
        Some(&aid),
        1,
        "<p>2",
        &[("packs/board/lib.js", Some(&lib))],
        true,
    )
    .await;
    assert_eq!(s, 202, "{v}");
    assert_eq!(v["candidate"]["base"], 1);
    let cid = v["candidate"]["id"].as_str().unwrap().to_string();
    let n = clax_testkit::until("the candidate is published", || async {
        ts.store.candidate(&cid).unwrap().unwrap().version_n
    })
    .await;
    assert_eq!(n, 2);
    assert_eq!(current(&ts, &aid), 2);
}

#[tokio::test]
async fn of_two_candidates_on_one_base_the_first_to_pass_wins_and_the_other_is_a_conflict() {
    let ts = TestServer::spawn().await;
    let aid = board(&ts).await;
    hold_candidates(&ts);
    let (one, two) = (commented_library("first"), commented_library("second"));
    let (s, a) = publish(
        &ts,
        Some(&aid),
        1,
        "<p>a",
        &[("packs/board/lib.js", Some(&one))],
        true,
    )
    .await;
    assert_eq!(s, 202, "{a}");
    let (s, b) = publish(
        &ts,
        Some(&aid),
        1,
        "<p>b",
        &[("packs/board/lib.js", Some(&two))],
        true,
    )
    .await;
    assert_eq!(s, 202, "{b}");
    let (a, b) = (
        a["candidate"]["id"].as_str().unwrap(),
        b["candidate"]["id"].as_str().unwrap(),
    );
    let none = |_: &clax_store::candidates::Candidate| {};
    // The second passes first and becomes version 2.
    ts.store
        .settle_candidate_async(
            &AuditCtx::DAEMON,
            b,
            &none,
            &clax_store::candidates::plain_failure,
        )
        .await
        .unwrap();
    assert_eq!(current(&ts, &aid), 2);
    // The first, based on version 1, is refused: its base moved.
    ts.store
        .settle_candidate_async(
            &AuditCtx::DAEMON,
            a,
            &none,
            &clax_store::candidates::plain_failure,
        )
        .await
        .unwrap();
    let first = ts.store.candidate(a).unwrap().unwrap();
    assert_eq!(first.state, CandidateState::Refused);
    assert_eq!(first.reason.as_deref(), Some("conflict"));
    assert_eq!(first.detail.as_ref().unwrap()["current"], 2);
    assert_eq!(current(&ts, &aid), 2);
    let err = clax_store::candidates::refusal_error(&first);
    assert!(
        matches!(err, clax_core::CoreError::Conflict { current: 2 }),
        "{err:?}"
    );
}

/// What a git client holding a token of `aid`'s repository finds of the
/// bytes `secret`: whether a ref names a candidate, whether the
/// advertisement mentions one, whether the repository holds the bytes'
/// blob, and whether an upload-pack request for that blob by its ID
/// answers a pack.
async fn reachable_over_git(
    content: &clax_content_git::MemGitContent,
    aid: &str,
    secret: &[u8],
) -> (bool, bool, bool, bool) {
    use clax_git::Repo;
    use clax_git::server::{Access, GitRequest, ServeOptions, serve};
    let repo = content
        .host()
        .repo(&clax_git::versions::repo_name(aid))
        .unwrap();
    let blob = clax_git::Object::blob(secret.to_vec()).id();
    let refs = repo.refs().await.unwrap();
    let named = refs.keys().any(|r| r.contains("candidates"));
    let held = repo.read_object(&blob).await.unwrap().is_some();
    let get = GitRequest {
        method: "GET",
        rest: "info/refs",
        query: Some("service=git-upload-pack"),
        content_encoding: None,
        body: &[],
    };
    let advertised = serve(&repo, Access::Read, &get, &ServeOptions::default())
        .await
        .response
        .body;
    let mut want = Vec::new();
    clax_git::pktline::write(&mut want, format!("want {}\n", blob.to_hex()).as_bytes());
    want.extend_from_slice(clax_git::pktline::FLUSH);
    clax_git::pktline::write(&mut want, b"done\n");
    let post = GitRequest {
        method: "POST",
        rest: "git-upload-pack",
        query: None,
        content_encoding: None,
        body: &want,
    };
    let answer = serve(&repo, Access::Read, &post, &ServeOptions::default())
        .await
        .response
        .body;
    (
        named,
        String::from_utf8_lossy(&advertised).contains("candidates"),
        held,
        answer.windows(4).any(|w| w == b"PACK"),
    )
}

/// A hosted Clax serves an artifact's repository over git to everyone
/// holding one of its tokens, whose people may not all see a candidate's
/// proposer's work. A candidate's files are never in that repository:
/// while it checks and once it is refused, no ref names it, the
/// advertisement lists none, and its files' objects are neither held nor
/// fetched by ID; they are read only through Clax's routes. The version
/// it becomes is written then, as any publish.
#[tokio::test]
async fn a_candidates_files_are_never_in_the_repository_git_serves() {
    let content = Arc::new(clax_content_git::MemGitContent::in_memory(
        clax_git::Person {
            name: "Clax".into(),
            email: "clax@users.clax.dev".into(),
        },
        Arc::new(clax_core::working::SystemClock),
    ));
    let ts = TestServer::spawn_on_one_connection(content.clone()).await;
    let aid = board(&ts).await;
    hold_candidates(&ts);
    let page = "<p>a page no other person may see yet";
    let broken = broken_case();
    let (s, v) = publish(
        &ts,
        Some(&aid),
        1,
        page,
        &[("packs/board/cases/move-to-doing.json", Some(&broken))],
        true,
    )
    .await;
    assert_eq!(s, 202, "{v}");
    let cid = v["candidate"]["id"].as_str().unwrap().to_string();
    let id = ArtifactId::parse(&aid).unwrap();
    assert_eq!(kept(&ts, &id, &cid).await.unwrap(), page.as_bytes());
    for secret in [page.as_bytes(), broken.as_bytes()] {
        assert_eq!(
            reachable_over_git(&content, &aid, secret).await,
            (false, false, false, false),
            "while it checks"
        );
    }
    let none = |_: &clax_store::candidates::Candidate| {};
    ts.store
        .settle_candidate_async(
            &AuditCtx::DAEMON,
            &cid,
            &none,
            &clax_store::candidates::plain_failure,
        )
        .await
        .unwrap();
    let refused = ts.store.candidate(&cid).unwrap().unwrap();
    assert_eq!(refused.reason.as_deref(), Some("tests_failed"));
    assert!(kept(&ts, &id, &cid).await.is_some(), "kept for its keep");
    for secret in [page.as_bytes(), broken.as_bytes()] {
        assert_eq!(
            reachable_over_git(&content, &aid, secret).await,
            (false, false, false, false),
            "once refused"
        );
    }
}

/// A candidate is published with the files it was proposed with, or not
/// at all: a ref a write token pushes under the name its branch would have
/// had in git (`refs/heads/candidates/<ID>`) is no part of it, and a
/// branch whose files changed after its proposal is refused
/// `candidate_changed`, its base staying current.
#[tokio::test]
async fn a_candidate_is_published_only_with_the_files_it_was_proposed_with() {
    use clax_core::content::{NewFile, VersionWrite};
    use clax_git::Repo;
    let content = Arc::new(clax_content_git::MemGitContent::in_memory(
        clax_git::Person {
            name: "Clax".into(),
            email: "clax@users.clax.dev".into(),
        },
        Arc::new(clax_core::working::SystemClock),
    ));
    let ts = TestServer::spawn_on_one_connection(content.clone()).await;
    let aid = board(&ts).await;
    let id = ArtifactId::parse(&aid).unwrap();
    hold_candidates(&ts);
    let lib = commented_library("proposed");
    let (s, v) = publish(
        &ts,
        Some(&aid),
        1,
        "<p>2",
        &[("packs/board/lib.js", Some(&lib))],
        true,
    )
    .await;
    assert_eq!(s, 202, "{v}");
    let cid = v["candidate"]["id"].as_str().unwrap().to_string();
    // A write token's push of a ref by that name, holding other files.
    let repo = content
        .host()
        .repo(&clax_git::versions::repo_name(&aid))
        .unwrap();
    let head = repo.refs().await.unwrap()[clax_git::MAIN];
    let tree = repo.read_commit_meta(&head).await.unwrap().unwrap().tree;
    let mut changes = clax_git::tree::Changes::new();
    changes.insert("index.html".into(), Some(b"<p>pushed".to_vec()));
    let (tree, mut objects) = clax_git::tree::build_tree(&repo, Some(tree), &changes)
        .await
        .unwrap();
    let sig = clax_git::Signature::utc(
        &clax_git::Person {
            name: "Rae".into(),
            email: "rae@example.com".into(),
        },
        1_800_000_000,
    );
    let commit = clax_git::Commit {
        tree,
        parents: vec![head],
        author: sig.clone(),
        committer: sig,
        message: "pushed\n".into(),
    }
    .to_object()
    .unwrap();
    let pushed = commit.id();
    objects.push(commit);
    let name = format!("refs/heads/candidates/{cid}");
    let st = repo
        .apply(
            objects,
            &[clax_git::RefUpdate::new(name.as_str(), None, Some(pushed))],
            true,
        )
        .await
        .unwrap();
    assert!(st.iter().all(|s| s.is_ok()), "{st:?}");
    let none = |_: &clax_store::candidates::Candidate| {};
    let settle = |cid: String| {
        let store = ts.store.clone();
        async move {
            store
                .settle_candidate_async(
                    &AuditCtx::DAEMON,
                    &cid,
                    &none,
                    &clax_store::candidates::plain_failure,
                )
                .await
                .unwrap()
        }
    };
    settle(cid.clone()).await;
    assert_eq!(
        ts.store.candidate(&cid).unwrap().unwrap().version_n,
        Some(2)
    );
    let read = |n: u32, path: &str| ts.store.read_file(&id, n, path).unwrap().unwrap().0;
    assert_eq!(read(2, "index.html"), b"<p>2");
    assert_eq!(read(2, "packs/board/lib.js"), lib.as_bytes());
    // A branch whose page changed after its proposal is refused.
    let again = commented_library("again");
    let (s, v) = publish(
        &ts,
        Some(&aid),
        2,
        "<p>3",
        &[("packs/board/lib.js", Some(&again))],
        true,
    )
    .await;
    assert_eq!(s, 202, "{v}");
    let changed = v["candidate"]["id"].as_str().unwrap().to_string();
    let content_store = ts.store.content();
    let cand = ts.store.candidate(&changed).unwrap().unwrap();
    let mut held = Vec::new();
    for path in cand.files.keys().filter(|p| !cand.carried.contains(p)) {
        let bytes = if path == "index.html" {
            b"<p>swapped".to_vec()
        } else {
            content_store
                .read_branch_file(&id, &changed, path)
                .await
                .unwrap()
                .unwrap()
        };
        held.push((path.clone(), bytes));
    }
    content_store.drop_branch(&id, &changed).await.unwrap();
    let write = VersionWrite {
        carry: cand.carried.iter().map(String::as_str).collect(),
        put: held
            .iter()
            .map(|(path, bytes)| NewFile {
                path,
                bytes,
                content_type: "",
            })
            .collect(),
        ..Default::default()
    };
    content_store
        .write_branch(&id, &changed, 2, &write)
        .await
        .unwrap();
    settle(changed.clone()).await;
    let refused = ts.store.candidate(&changed).unwrap().unwrap();
    assert_eq!(refused.reason.as_deref(), Some("candidate_changed"));
    assert_eq!(current(&ts, &aid), 2);
}

#[tokio::test]
async fn a_candidate_left_checking_is_settled_by_the_next_process() {
    let ts = TestServer::spawn().await;
    let aid = board(&ts).await;
    hold_candidates(&ts);
    let lib = commented_library("restart");
    let (s, v) = publish(
        &ts,
        Some(&aid),
        1,
        "<p>2",
        &[("packs/board/lib.js", Some(&lib))],
        true,
    )
    .await;
    assert_eq!(s, 202, "{v}");
    let cid = v["candidate"]["id"].as_str().unwrap().to_string();
    assert_eq!(
        ts.store.candidate(&cid).unwrap().unwrap().state,
        CandidateState::Checking
    );
    // The process that proposed it stops settling; the next one picks it
    // up at its start.
    let next = ts.reopened().await;
    let n = clax_testkit::until("the next process publishes it", || async {
        next.store.candidate(&cid).unwrap().unwrap().version_n
    })
    .await;
    assert_eq!(n, 2);
    assert_eq!(current(&next, &aid), 2);
}

#[tokio::test]
async fn a_sandbox_runner_settles_candidates_as_a_publish_ran_cases() {
    // The same answer under the daemon's own runner, installed again.
    let ts = TestServer::spawn().await;
    let tests = clax_server::pack_tests::Tests::new(
        Arc::new(SandboxTests::for_daemon()),
        &ts.store,
        Arc::new(clax_core::working::SystemClock),
        std::time::Duration::from_secs(120),
    );
    ts.store.set_version_check(Arc::new(
        clax_server::packs::PackCheck::for_daemon().with_tests(tests),
    ));
    let aid = board(&ts).await;
    let lib = commented_library("three");
    let (s, v) = publish(
        &ts,
        Some(&aid),
        1,
        "<p>2",
        &[("packs/board/lib.js", Some(&lib))],
        false,
    )
    .await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(v["candidate"]["state"], "published");
}

/// The read routes: the list, one candidate with its checks and files,
/// one file of its branch, and a version's checks.
#[tokio::test]
async fn a_candidate_is_read_with_its_checks_and_files() {
    let ts = TestServer::spawn().await;
    let aid = board(&ts).await;
    let broken = broken_case();
    let (s, v) = publish(
        &ts,
        Some(&aid),
        1,
        "<p>2",
        &[("packs/board/cases/move-to-doing.json", Some(&broken))],
        false,
    )
    .await;
    assert_eq!(s, 400, "{v}");
    let get = |path: String| {
        let ts = &ts;
        async move { send(ts.authed(ts.client.get(format!("{}{path}", ts.base)))).await }
    };
    let (s, list) = get(format!("/api/artifacts/{aid}/candidates")).await;
    assert_eq!(s, 200, "{list}");
    let c = &list["candidates"][0];
    assert_eq!(
        (&c["state"], &c["reason"]),
        (&json!("refused"), &json!("tests_failed"))
    );
    assert_eq!(
        (&c["checks_done"], &c["checks_total"]),
        (&json!(1), &json!(1))
    );
    assert_eq!(c["failing_case"], "move-to-doing");
    assert_eq!(c["files_kept"], true);
    let url = c["url"].as_str().unwrap().to_string();
    let (s, one) = get(url.clone()).await;
    assert_eq!(s, 200, "{one}");
    let one = &one["candidate"];
    assert_eq!(one["checks"][0]["failing"][0]["name"], "move-to-doing");
    assert!(one["checks"][0]["credits_milli"].is_i64(), "{one}");
    assert_eq!(
        one["detail"]["packs"][0]["cases"][0]["name"],
        "move-to-doing"
    );
    assert_eq!(one["files_kept"], true);
    assert!(
        one["files"]["packs/board/cases/move-to-doing.json"].is_object(),
        "{one}"
    );
    let res = ts
        .authed(ts.client.get(format!(
            "{}{url}/files/packs/board/cases/move-to-doing.json",
            ts.base
        )))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()["content-security-policy"], "sandbox");
    assert!(res.text().await.unwrap().contains("Done"));
    let (s, _) = get(format!("{url}/files/packs/board/nothing.js")).await;
    assert_eq!(s, 404);
    let (s, _) = get(format!("/api/artifacts/{aid}/candidates/nope")).await;
    assert_eq!(s, 404);
    // Version 1's checks on a new build: one started and decided.
    let id = ArtifactId::parse(&aid).unwrap();
    let k = ts
        .store
        .start_version_check(
            &AuditCtx::DAEMON,
            &id,
            1,
            &clax_store::candidates::NewCheck::cases("board", "sha256:x", "next"),
        )
        .unwrap();
    let (s, v) = get(format!("/api/artifacts/{aid}/versions/1/checks")).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["checks"][0]["id"], k.id.as_str());
    assert_eq!(v["checks"][0]["state"], "running");
}

/// On a hosted Clax a candidate is read only by those who reach its clax:
/// its maker; another person once it is shared with them; the instance's
/// admin's export leaves its steps out until then.
#[tokio::test(flavor = "multi_thread")]
async fn a_hosted_candidate_is_read_by_those_who_reach_its_clax() {
    let h = Hosted::new("2026-12-01T10:00:00Z", |_| {}).await;
    let admin = h.owner().await;
    let mia = h.person(&admin, "Mia", None).await;
    let bo = h
        .person(&admin, "Bo", Some(json!("clax:collaborator")))
        .await;
    let mut files = board_files(&[]);
    files["index.html"] = json!({"content": "<p>1"});
    let aid = h.made_by(&mia, "Board", files).await.unwrap();
    hold_candidates(&h.ts);
    let lib = commented_library("hosted");
    let mut files = board_files(&[("packs/board/lib.js", Some(&lib))]);
    files["index.html"] = json!({"content": "<p>2"});
    let req: clax_core::publish::PublishRequest =
        serde_json::from_value(json!({"if_version": 1, "files": files})).unwrap();
    let mut p = clax_core::publish::validate(req).unwrap();
    p.person = Some(mia.pid.clone());
    let id = ArtifactId::parse(&aid).unwrap();
    let proposed =
        h.ts.store
            .propose_version_async(&AuditCtx::DAEMON, &id, p, None)
            .await
            .unwrap();
    let clax_store::candidates::Proposed::Checking(cand, _) = proposed else {
        panic!("a changed pack is proposed");
    };
    let list = format!("/api/artifacts/{aid}/candidates");
    let one = format!("/api/artifacts/{aid}/candidates/{}", cand.id);
    let file = format!("{one}/files/packs/board/lib.js");
    for (who, b) in [("the admin", &admin), ("Bo", &bo)] {
        for p in [&list, &one, &file] {
            let (s, v) = h.api(b, Method::GET, p, None).await;
            assert_eq!(s, 404, "{who}: {p}: {v}");
        }
    }
    // The owner's export (the daemon token's) leaves out what is out of
    // the owner's reach.
    let export = || async {
        let res =
            h.ts.authed(
                h.ts.client
                    .get(format!("{}/api/toolpath/export?shape=journal", h.ts.base)),
            )
            .send()
            .await
            .unwrap();
        (res.status().as_u16(), res.text().await.unwrap())
    };
    let (s, body) = export().await;
    assert_eq!(s, 200, "{body}");
    assert!(!body.contains(&cand.id), "the owner's export leaves it out");
    let (s, v) = h.api(&mia, Method::GET, &one, None).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["candidate"]["state"], "checking");
    assert_eq!(v["candidate"]["person"], json!(mia.pid));
    h.share(&mia, &aid, &bo, "viewer").await;
    let (s, v) = h.api(&bo, Method::GET, &list, None).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["candidates"][0]["id"], cand.id.as_str());
    let r = h.req(&bo, Method::GET, &file).send().await.unwrap();
    assert_eq!(r.status(), 200);
    assert!(r.text().await.unwrap().contains("// hosted"));
    h.share(&mia, &aid, &admin, "viewer").await;
    let (_, body) = export().await;
    assert!(body.contains(&cand.id), "shared, its steps are exported");
    assert!(body.contains("clax.version.propose"), "{body}");
}

/// A refused candidate's branch and detail go after the time an
/// unpublished draft is kept; its row stays.
#[tokio::test]
async fn a_refused_candidates_branch_goes_after_its_keep() {
    let clock = Arc::new(clax_core::working::ManualClock::at("2026-12-01T10:00:00Z"));
    let ts = TestServer::spawn_with_clock(clock.clone()).await;
    let aid = board(&ts).await;
    let broken = broken_case();
    let (s, v) = publish(
        &ts,
        Some(&aid),
        1,
        "<p>2",
        &[("packs/board/cases/move-to-doing.json", Some(&broken))],
        false,
    )
    .await;
    assert_eq!(s, 400, "{v}");
    let id = ArtifactId::parse(&aid).unwrap();
    assert_eq!(ts.store.prune_refused_candidates_async().await.unwrap(), 0);
    let cid = ts.store.candidates_of(&id).unwrap().remove(0).id;
    assert!(kept(&ts, &id, &cid).await.is_some());
    let keep = clax_store::bot_runs::BOT_DRAFT_KEEP.as_secs() as i64;
    clock.advance(keep + 1);
    assert_eq!(ts.store.prune_refused_candidates_async().await.unwrap(), 1);
    assert!(kept(&ts, &id, &cid).await.is_none());
    let c = ts.store.candidates_of(&id).unwrap().remove(0);
    assert!(c.detail.is_none() && c.files_dropped_at.is_some());
    assert_eq!(c.reason.as_deref(), Some("tests_failed"));
}

/// Writes `store` as where `ts`'s home keeps new artifacts' versions.
fn keep_versions_in(ts: &TestServer, store: &str) {
    std::fs::write(
        ts.home.root().join("config.toml"),
        format!("[content]\nstore = \"{store}\"\n"),
    )
    .unwrap();
}

#[tokio::test]
async fn candidates_of_an_artifact_moved_into_git_are_kept_settled_and_proposed_there() {
    // A home that kept versions in files: a refused candidate's branch,
    // and one left checking.
    let first = TestServer::spawn().await;
    keep_versions_in(&first, "files");
    let ts = first.reopened().await;
    let aid = board(&ts).await;
    let id = ArtifactId::parse(&aid).unwrap();
    let broken = broken_case();
    let (s, v) = publish(
        &ts,
        Some(&aid),
        1,
        "<p>2",
        &[("packs/board/cases/move-to-doing.json", Some(&broken))],
        false,
    )
    .await;
    assert_eq!((s, code(&v)), (400, "tests_failed"), "{v}");
    let refused = ts.store.candidates_of(&id).unwrap().remove(0).id;
    hold_candidates(&ts);
    let lib = commented_library("moved");
    let (s, v) = publish(
        &ts,
        Some(&aid),
        1,
        "<p>2",
        &[("packs/board/lib.js", Some(&lib))],
        true,
    )
    .await;
    assert_eq!(s, 202, "{v}");
    let cid = v["candidate"]["id"].as_str().unwrap().to_string();
    assert!(kept(&ts, &id, &cid).await.is_some());
    // The next process keeps versions in git: it settles the candidate
    // left checking, and the artifact moves, in whichever order.
    keep_versions_in(&ts, "git");
    let next = ts.reopened().await;
    let store = next.store.clone();
    let mover = id.clone();
    let moved = tokio::task::spawn_blocking(move || store.move_content(&mover))
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(
            moved,
            clax_store::content_move::Moved::Moved(_) | clax_store::content_move::Moved::InGit
        ),
        "{moved:?}"
    );
    let n = clax_testkit::until("the next process publishes it", || async {
        next.store.candidate(&cid).unwrap().unwrap().version_n
    })
    .await;
    assert_eq!(n, 2);
    let native = next.store.native_content().unwrap().clone();
    assert!(native.in_git(&id).unwrap());
    assert_eq!(
        next.store
            .read_file(&id, 2, "packs/board/lib.js")
            .unwrap()
            .unwrap()
            .0,
        lib.as_bytes()
    );
    // The refused candidate's branch stays beside the assets, its files
    // readable.
    assert!(kept(&next, &id, &refused).await.is_some());
    assert_eq!(
        next.store
            .content()
            .read_branch_file(&id, &refused, "packs/board/cases/move-to-doing.json")
            .await
            .unwrap()
            .unwrap(),
        broken.as_bytes()
    );
    // A new candidate on the moved artifact is checked and published in
    // git, and a failing one refused.
    let again = commented_library("in git");
    let (s, v) = publish(
        &next,
        Some(&aid),
        2,
        "<p>3",
        &[("packs/board/lib.js", Some(&again))],
        false,
    )
    .await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(v["candidate"]["state"], "published", "{v}");
    assert!(!next.home.version_dir(&id, 3).exists());
    let (s, v) = publish(
        &next,
        Some(&aid),
        3,
        "<p>4",
        &[("packs/board/cases/move-to-doing.json", Some(&broken))],
        false,
    )
    .await;
    assert_eq!((s, code(&v)), (400, "tests_failed"), "{v}");
    assert_eq!(current(&next, &aid), 3);
}

// ---------------------------------------------------------------------------
// ClaxBot's draft.publish waits on its candidate
// ---------------------------------------------------------------------------

const KEY: &str = "sk-ant-api03-FAKEKEYFORTESTS-wxyz";

/// The compute [`Gated`] says each case used.
const CASE_COMPUTE: i64 = 128_000;

/// The daemon's sandbox runner, whose cases wait for the test to open the
/// gate and are each said to use [`CASE_COMPUTE`].
struct Gated {
    inner: SandboxTests,
    gate: tokio::sync::Semaphore,
    started: std::sync::atomic::AtomicUsize,
    /// The build it says it is, when the test changed it.
    build: std::sync::Mutex<Option<String>>,
}

impl Gated {
    fn open(&self) {
        self.gate
            .add_permits(tokio::sync::Semaphore::MAX_PERMITS / 2);
    }

    fn started(&self) -> usize {
        self.started.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Says it is build `build` from now on, as a daemon restarted on a
    /// new build is.
    fn rebuild(&self, build: &str) {
        *self.build.lock().unwrap() = Some(build.to_string());
    }
}

#[async_trait::async_trait]
impl clax_server::pack_tests::PackTests for Gated {
    fn build(&self) -> String {
        self.build
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(|| clax_server::pack_tests::PackTests::build(&self.inner))
    }

    async fn run(
        &self,
        pack: &clax_pack::ValidPack,
        packs: &[clax_pack::ValidPack],
        names: &[String],
    ) -> clax_server::pack_tests::CaseResults {
        self.run_metered(pack, packs, names, None).await.0
    }

    async fn run_metered(
        &self,
        pack: &clax_pack::ValidPack,
        packs: &[clax_pack::ValidPack],
        names: &[String],
        _payer: Option<&str>,
    ) -> (clax_server::pack_tests::CaseResults, i64) {
        self.started
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        drop(self.gate.acquire().await.unwrap());
        let out = clax_server::pack_tests::PackTests::run(&self.inner, pack, packs, names).await;
        let n = i64::try_from(out.len()).unwrap();
        (out, CASE_COMPUTE * n)
    }
}

/// Installs a [`Gated`] runner, closed, as `ts`'s version check.
fn gate(ts: &TestServer) -> Arc<Gated> {
    let gated = Arc::new(Gated {
        inner: SandboxTests::for_daemon(),
        gate: tokio::sync::Semaphore::new(0),
        started: std::sync::atomic::AtomicUsize::new(0),
        build: std::sync::Mutex::new(None),
    });
    let tests = clax_server::pack_tests::Tests::new(
        gated.clone(),
        &ts.store,
        Arc::new(clax_core::working::SystemClock),
        ts.state.publish_timeout,
    );
    ts.store.set_version_check(Arc::new(
        clax_server::packs::PackCheck::for_daemon().with_tests(tests),
    ));
    gated
}

/// Points `ts`'s runs at `fake`, its instance key set.
async fn on_fake(ts: &TestServer, fake: &FakeMessages) {
    use clax_store::bot_settings::Setting;
    ts.store
        .set_bot_settings(
            &AuditCtx::DAEMON,
            &[
                (Setting::BaseUrl, Some(json!(fake.base))),
                // Far past the watchdog's guard: a loaded machine never has
                // it end a script.
                (Setting::ScriptCpuMs, Some(json!(600_000))),
            ],
        )
        .unwrap();
    let res = ts
        .client
        .put(format!("{}/api/admin/provider/key", ts.base))
        .header("cookie", ts.owner_cookie())
        .json(&json!({"key": KEY}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
}

/// The state of a daemon whose driver runs.
fn driving(s: &mut clax_http::state::AppState) {
    let d = clax_server::bot::driver(s);
    clax_server::bot::start_driver(&d);
}

/// A daemon driving runs against a fake whose turns are `turns`, and the
/// board clax on it; and the fake.
async fn bot_board(turns: Vec<Turn>) -> (TestServer, FakeMessages, String) {
    let fake = FakeMessages::start(turns).await;
    let ts = TestServer::spawn_with(driving).await;
    on_fake(&ts, &fake).await;
    let aid = board(&ts).await;
    (ts, fake, aid)
}

/// Sends a thread on `aid` to ClaxBot: the run's ID.
async fn send_to_claxbot(ts: &TestServer, aid: &str) -> String {
    let tid = ts.thread(aid, 1, "Note the library.").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let res = ts
        .client
        .post(format!(
            "{}/api/artifacts/{aid}/threads/{tid}/send",
            ts.base
        ))
        .header("cookie", ts.owner_cookie())
        .json(&json!({"to": "claxbot"}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let v: Value = res.json().await.unwrap();
    v["run"]["id"].as_str().unwrap().to_string()
}

/// A script that comments the board's library (another hash, its cases to
/// run) and publishes: the version, or the code it is refused.
fn commenting_script() -> String {
    "const lib = await clax.files.read('packs/board/lib.js');
     await clax.files.write('packs/board/lib.js', '// noted\\n' + lib);
     try { const p = await clax.draft.publish({note: 'Notes the library'}); return p.version; }
     catch (e) { return e.code; }"
        .to_string()
}

/// A script that breaks the board's `move-to-doing` case and publishes.
fn breaking_script() -> String {
    let from = json!(r#""result": { "id": "c1", "title": "Write the spec", "column": "Doing" }"#);
    let to = json!(r#""result": { "id": "c1", "title": "Write the spec", "column": "Done" }"#);
    format!(
        "const path = 'packs/board/cases/move-to-doing.json';
         const c = await clax.files.read(path);
         await clax.files.write(path, c.replace({from}, {to}));
         try {{ const p = await clax.draft.publish(); return p.version; }}
         catch (e) {{ return e.code; }}"
    )
}

/// Run `rid`'s row once `ok` holds of it.
async fn run_when(
    ts: &TestServer,
    rid: &str,
    what: &str,
    ok: impl Fn(&clax_store::bot_runs::Run) -> bool,
) -> clax_store::bot_runs::Run {
    clax_testkit::until(what, || async {
        ts.store.run(rid).unwrap().filter(|r| ok(r))
    })
    .await
}

/// The candidates run `rid` proposed.
fn candidates_of_run(
    ts: &TestServer,
    aid: &str,
    rid: &str,
) -> Vec<clax_store::candidates::Candidate> {
    ts.store
        .candidates_of(&ArtifactId::parse(aid).unwrap())
        .unwrap()
        .into_iter()
        .filter(|c| c.bot_run.as_deref() == Some(rid))
        .collect()
}

/// The journal row of run `rid`'s `draft.publish` call.
fn publish_row(ts: &TestServer, rid: &str) -> clax_store::bot_runs::CallEntry {
    (1..10)
        .flat_map(|n| ts.store.bot_calls(rid, n).unwrap())
        .find(|e| e.op() == "draft.publish")
        .expect("draft.publish is journaled")
}

fn parked(r: &clax_store::bot_runs::Run) -> bool {
    r.status == clax_store::bot_runs::RunStatus::Parked
}

/// A run whose script publishes a changed pack parks on its candidate,
/// holding no driver and so no sandbox, while the cases run; it is woken
/// when the candidate is published and goes on with the version. A wake
/// while the candidate checks parks it again and proposes nothing more;
/// the call is answered once, from the journal, and the suite is charged
/// on the run's step.
#[tokio::test(flavor = "multi_thread")]
async fn a_scripts_publish_parks_on_its_candidate_and_resumes_with_the_version() {
    let (ts, fake, aid) = bot_board(vec![
        Turn::script("tu_1", "Note the library", &commenting_script()),
        Turn::finish("Noted the library."),
    ])
    .await;
    let gated = gate(&ts);
    let rid = send_to_claxbot(&ts, &aid).await;
    // The run parks on its draft.publish while the cases have started and
    // wait: the run is unclaimed, its script attempt ended.
    let row = run_when(&ts, &rid, "the run parks", parked).await;
    assert!(row.claimed_by.is_none(), "{row:?}");
    clax_testkit::until("the cases start", || async {
        (gated.started() > 0).then_some(())
    })
    .await;
    let parking = ts.store.run_parking(&rid).unwrap().unwrap();
    assert_eq!(
        parking.waiting_on.as_ref().unwrap()["op"],
        "draft.publish",
        "{parking:?}"
    );
    let cands = candidates_of_run(&ts, &aid, &rid);
    assert_eq!(cands.len(), 1);
    assert_eq!(cands[0].state, CandidateState::Checking);
    assert_eq!(current(&ts, &aid), 1);
    // Woken while its candidate checks, the step runs again and parks
    // again on the same candidate.
    ts.store.unpark_run(&rid, ts.store.now_utc()).unwrap();
    ts.state.bot.runs.started(&rid);
    clax_testkit::until("the run parks again", || async {
        let p = ts.store.run_parking(&rid).unwrap()?;
        let again = p.parks >= 2 && parked(&ts.store.run(&rid).unwrap()?);
        again.then_some(())
    })
    .await;
    assert_eq!(candidates_of_run(&ts, &aid, &rid).len(), 1, "proposed once");
    // The cases go on: the candidate is published and the run resumes.
    gated.open();
    let done = run_when(&ts, &rid, "the run finishes", |r| r.status.is_terminal()).await;
    assert_eq!(
        done.status,
        clax_store::bot_runs::RunStatus::Finished,
        "{done:?}"
    );
    assert_eq!(current(&ts, &aid), 2);
    let cands = candidates_of_run(&ts, &aid, &rid);
    assert_eq!(cands.len(), 1, "proposed once");
    assert_eq!(
        (cands[0].state, cands[0].version_n),
        (CandidateState::Published, Some(2))
    );
    let row = publish_row(&ts, &rid);
    assert!(row.ok(), "{row:?}");
    assert_eq!(row.result(), &json!({"version": 2}));
    // The version is the run's: its suite charged on the step that
    // proposed it.
    let step = cands[0].bot_step.unwrap();
    assert_eq!(row.step_n(), step);
    let charged: Vec<(Option<String>, Option<i64>, i64)> = ts
        .store
        .usage_rows(clax_store::roles::OWNER, ts.store.now_utc())
        .unwrap()
        .into_iter()
        .filter(|r| r.line == "tests.compute.board" && r.run_id.is_some())
        .map(|r| (r.run_id, r.step_n, r.qty))
        .collect();
    // (The board's first version, made outside any run, paid for its own.)
    assert_eq!(charged, [(Some(rid.clone()), Some(step), 2 * CASE_COMPUTE)]);
    let checks = ts.store.candidate_checks(&cands[0].id).unwrap();
    assert_eq!(checks[0].charged_run.as_deref(), Some(rid.as_str()));
    assert_eq!(checks[0].compute, Some(2 * CASE_COMPUTE));
    assert_eq!(fake.left(), 0);
}

/// A run whose script publishes a failing case parks, and its call is
/// answered `tests_failed` when the candidate is refused: the script's
/// catch sees the code, no version is made.
#[tokio::test(flavor = "multi_thread")]
async fn a_scripts_publish_whose_case_fails_is_answered_tests_failed() {
    let (ts, _fake, aid) = bot_board(vec![
        Turn::script("tu_1", "Break the case", &breaking_script()),
        Turn::finish("The case failed."),
    ])
    .await;
    let rid = send_to_claxbot(&ts, &aid).await;
    let done = run_when(&ts, &rid, "the run finishes", |r| r.status.is_terminal()).await;
    assert_eq!(
        done.status,
        clax_store::bot_runs::RunStatus::Finished,
        "{done:?}"
    );
    assert_eq!(current(&ts, &aid), 1);
    let cands = candidates_of_run(&ts, &aid, &rid);
    assert_eq!(cands.len(), 1);
    assert_eq!(cands[0].reason.as_deref(), Some("tests_failed"));
    let row = publish_row(&ts, &rid);
    assert!(!row.ok(), "{row:?}");
    assert_eq!(row.result()["code"], "tests_failed");
    assert!(
        row.result()["message"]
            .as_str()
            .unwrap()
            .starts_with("tests_failed: packs/board: 1 of 2 tests"),
        "{row:?}"
    );
}

/// A run cancelled while it waits on its candidate withdraws it: the cases
/// already running end, and the candidate is refused `run_cancelled`
/// instead of published, so nothing the cancelled run asked for becomes a
/// version after the cancel.
#[tokio::test(flavor = "multi_thread")]
async fn a_run_cancelled_while_its_candidate_checks_withdraws_it() {
    let (ts, _fake, aid) = bot_board(vec![
        Turn::script("tu_1", "Note the library", &commenting_script()),
        Turn::finish("Noted the library."),
    ])
    .await;
    let gated = gate(&ts);
    let rid = send_to_claxbot(&ts, &aid).await;
    run_when(&ts, &rid, "the run parks", parked).await;
    clax_testkit::until("the cases start", || async {
        (gated.started() > 0).then_some(())
    })
    .await;
    ts.store.cancel_run(&AuditCtx::DAEMON, &rid).unwrap();
    gated.open();
    let cid = candidates_of_run(&ts, &aid, &rid).remove(0).id;
    let refused = clax_testkit::until("the candidate settles", || async {
        ts.store
            .candidate(&cid)
            .unwrap()
            .filter(|c| c.state != CandidateState::Checking)
    })
    .await;
    assert_eq!(refused.state, CandidateState::Refused);
    assert_eq!(refused.reason.as_deref(), Some("run_cancelled"));
    assert_eq!(current(&ts, &aid), 1);
}

/// A candidate whose proposer loses the right to publish while it checks
/// is refused `forbidden` at acceptance, as a pushed commit whose pusher
/// lost it is; the same proposer's candidate settled before is published.
#[tokio::test]
async fn a_candidate_whose_proposer_lost_the_right_while_it_checked_is_refused() {
    let h = Hosted::new("2026-12-01T10:00:00Z", |_| {}).await;
    let admin = h.owner().await;
    let mia = h.person(&admin, "Mia", None).await;
    let mut files = board_files(&[]);
    files["index.html"] = json!({"content": "<p>1"});
    let aid = h.made_by(&mia, "Board", files).await.unwrap();
    let id = ArtifactId::parse(&aid).unwrap();
    hold_candidates(&h.ts);
    let propose = |base: u32, note: &str| {
        let lib = commented_library(note);
        let mut files = board_files(&[("packs/board/lib.js", Some(&lib))]);
        files["index.html"] = json!({"content": format!("<p>{note}")});
        let req: clax_core::publish::PublishRequest =
            serde_json::from_value(json!({"if_version": base, "files": files})).unwrap();
        let mut p = clax_core::publish::validate(req).unwrap();
        p.person = Some(mia.pid.clone());
        let (store, id) = (h.ts.store.clone(), id.clone());
        async move {
            match store
                .propose_version_async(&AuditCtx::DAEMON, &id, p, None)
                .await
                .unwrap()
            {
                clax_store::candidates::Proposed::Checking(cand, _) => cand.id,
                other => panic!("a changed pack is proposed: {other:?}"),
            }
        }
    };
    let none = |_: &clax_store::candidates::Candidate| {};
    let settle = |cid: String| {
        let store = h.ts.store.clone();
        async move {
            store
                .settle_candidate_async(
                    &AuditCtx::DAEMON,
                    &cid,
                    &none,
                    &clax_store::candidates::plain_failure,
                )
                .await
                .unwrap()
        }
    };
    let first = propose(1, "kept").await;
    settle(first.clone()).await;
    assert_eq!(
        h.ts.store.candidate(&first).unwrap().unwrap().version_n,
        Some(2)
    );
    let second = propose(2, "revoked").await;
    h.ts.store
        .revoke_person(&AuditCtx::DAEMON, &mia.pid)
        .unwrap();
    settle(second.clone()).await;
    let refused = h.ts.store.candidate(&second).unwrap().unwrap();
    assert_eq!(refused.reason.as_deref(), Some("forbidden"), "{refused:?}");
    assert_eq!(current(&h.ts, &aid), 2);
}

/// The owner's charges for the board's cases this week: each row's
/// compute.
fn board_charges(ts: &TestServer) -> Vec<i64> {
    ts.store
        .usage_rows(clax_store::roles::OWNER, ts.store.now_utc())
        .unwrap()
        .into_iter()
        .filter(|r| r.line == "tests.compute.board")
        .map(|r| r.qty)
        .collect()
}

/// `ts`'s candidate `cid`, settled now.
async fn settle_now(ts: &TestServer, cid: &str) -> clax_store::candidates::Candidate {
    let none = |_: &clax_store::candidates::Candidate| {};
    ts.store
        .settle_candidate_async(
            &AuditCtx::DAEMON,
            cid,
            &none,
            &clax_store::candidates::plain_failure,
        )
        .await
        .unwrap();
    ts.store.candidate(cid).unwrap().unwrap()
}

/// Results are kept by pack hash and build: a second candidate carrying a
/// pack whose suite another candidate already ran (another clax with the
/// same pack) is answered from that result and charged nothing, and so is
/// a candidate whose result was kept before its process stopped, short of
/// deciding its check.
#[tokio::test]
async fn a_suite_already_kept_answers_a_candidate_and_charges_nothing() {
    let ts = TestServer::spawn().await;
    let gated = gate(&ts);
    gated.open();
    let (one, two) = (board(&ts).await, board(&ts).await);
    let before = board_charges(&ts).len();
    hold_candidates(&ts);
    let lib = commented_library("shared");
    let mut cids = Vec::new();
    for aid in [&one, &two] {
        let (s, v) = publish(
            &ts,
            Some(aid),
            1,
            "<p>2",
            &[("packs/board/lib.js", Some(&lib))],
            true,
        )
        .await;
        assert_eq!(s, 202, "{v}");
        cids.push(v["candidate"]["id"].as_str().unwrap().to_string());
    }
    let first = settle_now(&ts, &cids[0]).await;
    assert_eq!(first.version_n, Some(2));
    let started = gated.started();
    assert_eq!(board_charges(&ts).len(), before + 1, "the first pays");
    let second = settle_now(&ts, &cids[1]).await;
    assert_eq!(second.version_n, Some(2));
    assert_eq!(gated.started(), started, "nothing ran again");
    assert_eq!(board_charges(&ts).len(), before + 1, "nor was charged");
    let check = ts.store.candidate_checks(&cids[1]).unwrap().remove(0);
    assert_eq!(check.state, CheckState::Passed);
    assert_eq!((check.compute, check.charged.as_deref()), (Some(0), None));
    // A candidate whose suite's result was kept (with its charge, in one
    // transaction) before its process stopped: settled again, it runs and
    // charges nothing.
    let again = commented_library("kept before a stop");
    let (s, v) = publish(
        &ts,
        Some(&one),
        2,
        "<p>3",
        &[("packs/board/lib.js", Some(&again))],
        true,
    )
    .await;
    assert_eq!(s, 202, "{v}");
    let cid = v["candidate"]["id"].as_str().unwrap().to_string();
    let check = ts.store.candidate_checks(&cid).unwrap().remove(0);
    let pack = ts
        .store
        .version_packs(&ArtifactId::parse(&one).unwrap(), 2)
        .unwrap()
        .remove(0);
    let report = ts
        .store
        .pack_test_result(&pack.hash, &pack.clax_pack, &check.build)
        .unwrap()
        .unwrap()
        .report;
    ts.store
        .keep_pack_test_result(
            check.hash.as_deref().unwrap(),
            &pack.clax_pack,
            &check.build,
            clax_store::pack_tests::TestStatus::Passed,
            &report,
            16,
        )
        .unwrap();
    let charges = board_charges(&ts).len();
    let started = gated.started();
    assert_eq!(settle_now(&ts, &cid).await.version_n, Some(3));
    assert_eq!(
        (gated.started(), board_charges(&ts).len()),
        (started, charges)
    );
}

/// A candidate's acceptance runs no case: its checks are its evidence, and
/// its passed result outlives the other suites kept while it checked (a
/// result a candidate still checking names is never pruned). Its suite
/// ran and was charged once.
#[tokio::test]
async fn a_candidates_acceptance_runs_no_case_when_other_results_were_kept_meanwhile() {
    let ts = TestServer::spawn().await;
    let gated = gate(&ts);
    gated.open();
    let aid = board(&ts).await;
    hold_candidates(&ts);
    let lib = commented_library("outlived");
    let (s, v) = publish(
        &ts,
        Some(&aid),
        1,
        "<p>2",
        &[("packs/board/lib.js", Some(&lib))],
        true,
    )
    .await;
    assert_eq!(s, 202, "{v}");
    let cid = v["candidate"]["id"].as_str().unwrap().to_string();
    let (charges, started) = (board_charges(&ts).len(), gated.started());
    let store = ts.store.clone();
    let others = clax_server::pack_tests::KEPT_UNCARRIED + 1;
    // Once its check is decided, as many other suites' results are kept
    // as the store keeps unreferenced, and more.
    let kept_meanwhile = move |c: &clax_store::candidates::Candidate| {
        let check = store.candidate_checks(&c.id).unwrap().remove(0);
        for i in 0..others {
            store
                .keep_pack_test_result(
                    &format!("sha256:{i:064x}"),
                    "1.0",
                    &check.build,
                    clax_store::pack_tests::TestStatus::Passed,
                    &json!({}),
                    clax_server::pack_tests::KEPT_UNCARRIED,
                )
                .unwrap();
        }
    };
    ts.store
        .settle_candidate_async(
            &AuditCtx::DAEMON,
            &cid,
            &kept_meanwhile,
            &clax_store::candidates::plain_failure,
        )
        .await
        .unwrap();
    let cand = ts.store.candidate(&cid).unwrap().unwrap();
    assert_eq!(cand.version_n, Some(2), "{cand:?}");
    let one_suite = 2;
    assert_eq!(gated.started(), started + one_suite, "its suite ran once");
    assert_eq!(
        board_charges(&ts).len(),
        charges + 1,
        "and was charged once"
    );
    let check = ts.store.candidate_checks(&cid).unwrap().remove(0);
    let pack = ts
        .store
        .version_packs(&ArtifactId::parse(&aid).unwrap(), 2)
        .unwrap()
        .remove(0);
    assert!(
        ts.store
            .pack_test_result(&pack.hash, &pack.clax_pack, &check.build)
            .unwrap()
            .is_some(),
        "its result was not pruned while it checked"
    );
}

/// A candidate whose checks were decided on a build other than the one
/// that accepts it (a daemon restarted on a new build) is checked again
/// on this build as a check of its own, charged once for that build, and
/// its acceptance runs nothing.
#[tokio::test]
async fn a_candidate_checked_on_another_build_is_checked_again_before_it_is_accepted() {
    let ts = TestServer::spawn().await;
    let gated = gate(&ts);
    gated.open();
    let aid = board(&ts).await;
    hold_candidates(&ts);
    let lib = commented_library("rebuilt");
    let (s, v) = publish(
        &ts,
        Some(&aid),
        1,
        "<p>2",
        &[("packs/board/lib.js", Some(&lib))],
        true,
    )
    .await;
    assert_eq!(s, 202, "{v}");
    let cid = v["candidate"]["id"].as_str().unwrap().to_string();
    let charges = board_charges(&ts).len();
    let rebuilt = gated.clone();
    let on_check = move |_: &clax_store::candidates::Candidate| rebuilt.rebuild("next");
    ts.store
        .settle_candidate_async(
            &AuditCtx::DAEMON,
            &cid,
            &on_check,
            &clax_store::candidates::plain_failure,
        )
        .await
        .unwrap();
    let cand = ts.store.candidate(&cid).unwrap().unwrap();
    assert_eq!(cand.version_n, Some(2), "{cand:?}");
    let checks = ts.store.candidate_checks(&cid).unwrap();
    let decided: Vec<(&str, CheckState, bool)> = checks
        .iter()
        .map(|c| (c.build.as_str(), c.state, c.charged.is_some()))
        .collect();
    assert_eq!(decided.len(), 2, "{decided:?}");
    assert_ne!(decided[0].0, "next");
    assert_eq!(decided[1], ("next", CheckState::Passed, true));
    assert_eq!(
        board_charges(&ts).len(),
        charges + 2,
        "once for each build: its checks', nothing at acceptance"
    );
}

/// Who each record of `aid` after `seq` names, and through what: its kind,
/// actor and channel.
fn attributed_after(ts: &TestServer, aid: &str, seq: i64) -> Vec<(String, Value, Value)> {
    ts.store
        .events_after(seq, 1000)
        .unwrap()
        .into_iter()
        .filter(|r| r.ids.artifact.as_deref() == Some(aid))
        .map(|r| {
            let body: Value = serde_json::from_str(&r.body).unwrap();
            (
                r.kind,
                serde_json::from_str(&r.actor).unwrap(),
                body["via"].clone(),
            )
        })
        .collect()
}

/// A version published through a candidate is attributed exactly as the
/// same publish with no case to run: its `version.publish`, and its
/// check's decision, name whoever proposed it and through what, never
/// Clax itself.
#[tokio::test]
async fn a_version_published_through_a_candidate_is_attributed_to_its_proposer() {
    let ts = TestServer::spawn().await;
    let aid = board(&ts).await;
    let seq = last_seq(&ts);
    let (s, v) = publish(&ts, Some(&aid), 1, "<p>2", &[], false).await;
    assert_eq!(s, 201, "{v}");
    let plain = attributed_after(&ts, &aid, seq);
    assert_eq!(plain.len(), 1, "{plain:?}");
    let (_, actor, via) = plain.into_iter().next().unwrap();
    let seq = last_seq(&ts);
    let lib = commented_library("attributed");
    let (s, v) = publish(
        &ts,
        Some(&aid),
        2,
        "<p>3",
        &[("packs/board/lib.js", Some(&lib))],
        false,
    )
    .await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(v["candidate"]["state"], "published", "{v}");
    let records = attributed_after(&ts, &aid, seq);
    let kinds: Vec<&str> = records.iter().map(|(k, _, _)| k.as_str()).collect();
    assert_eq!(
        kinds,
        [
            "version.propose",
            "check.start",
            "check.result",
            "version.publish"
        ]
    );
    for (kind, a, v) in &records {
        assert_eq!((a, v), (&actor, &via), "{kind}");
    }
}

/// `POST …/versions:restore` of `version` over `if_version`, asking for an
/// answer at once when `at_once`.
async fn restore(
    ts: &TestServer,
    aid: &str,
    version: u32,
    if_version: u32,
    at_once: bool,
) -> (u16, Value) {
    let mut req = ts.authed(
        ts.client
            .post(format!("{}/api/artifacts/{aid}/versions:restore", ts.base))
            .json(&json!({"version": version, "if_version": if_version})),
    );
    if at_once {
        req = req.header("prefer", "respond-async");
    }
    send(req).await
}

/// A restore that brings back a pack undecided on this build is proposed
/// as a publish of the same files is: a candidate whose check runs its
/// cases, waited on (or answered at once with `Prefer: respond-async`),
/// published as the restore it is when they pass.
#[tokio::test]
async fn a_restore_whose_pack_is_undecided_is_a_candidate() {
    let ts = TestServer::spawn().await;
    let gated = gate(&ts);
    gated.open();
    let aid = board(&ts).await;
    let lib = commented_library("restored");
    let (s, v) = publish(
        &ts,
        Some(&aid),
        1,
        "<p>2",
        &[("packs/board/lib.js", Some(&lib))],
        false,
    )
    .await;
    assert_eq!(s, 201, "{v}");
    // A new build: version 1's pack has no result on it.
    gated.rebuild("next");
    let started = gated.started();
    let (s, v) = restore(&ts, &aid, 1, 2, false).await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(v["version"]["n"], 3, "{v}");
    assert_eq!(v["version"]["label"], "Restored v1", "{v}");
    assert_eq!(v["candidate"]["state"], "published", "{v}");
    let cid = v["candidate"]["id"].as_str().unwrap();
    let checks = ts.store.candidate_checks(cid).unwrap();
    let decided: Vec<(&str, &str, CheckState)> = checks
        .iter()
        .map(|c| (c.name.as_str(), c.build.as_str(), c.state))
        .collect();
    assert_eq!(decided, [("cases:board", "next", CheckState::Passed)]);
    assert_eq!(gated.started(), started + 2, "its suite ran once");
    // Version 3's files are version 1's.
    let id = ArtifactId::parse(&aid).unwrap();
    let (one, three) = (
        ts.store.get_version(&id, 1).unwrap().unwrap(),
        ts.store.get_version(&id, 3).unwrap().unwrap(),
    );
    let shas = |v: &clax_core::model::Version| -> Vec<(String, Option<String>)> {
        v.files
            .iter()
            .map(|(p, m)| (p.clone(), m.sha256.clone()))
            .collect()
    };
    assert_eq!(shas(&three), shas(&one));
    // Answered at once: the candidate, which settles after.
    gated.rebuild("later");
    let (s, v) = restore(&ts, &aid, 2, 3, true).await;
    assert_eq!(s, 202, "{v}");
    let cid = v["candidate"]["id"].as_str().unwrap().to_string();
    let n = clax_testkit::until("the restore's candidate is published", || async {
        ts.store.candidate(&cid).unwrap().unwrap().version_n
    })
    .await;
    assert_eq!(n, 4);
}

/// A candidate whose base is no longer current when its checks would run
/// is refused `conflict` before any of them runs, so its suite is neither
/// run nor charged.
#[tokio::test]
async fn a_candidate_whose_base_moved_is_refused_before_its_cases_run() {
    let ts = TestServer::spawn().await;
    let gated = gate(&ts);
    gated.open();
    let aid = board(&ts).await;
    let before = board_charges(&ts).len();
    hold_candidates(&ts);
    let lib = commented_library("late");
    let (s, v) = publish(
        &ts,
        Some(&aid),
        1,
        "<p>2",
        &[("packs/board/lib.js", Some(&lib))],
        true,
    )
    .await;
    assert_eq!(s, 202, "{v}");
    let cid = v["candidate"]["id"].as_str().unwrap().to_string();
    // A publish with nothing to check moves the base meanwhile.
    let (s, v) = publish(&ts, Some(&aid), 1, "<p>other", &[], false).await;
    assert_eq!(s, 201, "{v}");
    let started = gated.started();
    let refused = settle_now(&ts, &cid).await;
    assert_eq!(refused.reason.as_deref(), Some("conflict"));
    assert_eq!(gated.started(), started, "no case ran");
    assert_eq!(board_charges(&ts).len(), before, "nothing was charged");
    let check = ts.store.candidate_checks(&cid).unwrap().remove(0);
    assert_eq!(check.state, CheckState::Skipped);
}

/// The candidates list is paged, newest first, with a cursor to the next
/// page; `kept=true` leaves out those published and those refused whose
/// files went, which the version menu does not show.
#[tokio::test]
async fn the_candidates_list_is_paged_and_lists_only_kept_ones_when_asked() {
    let ts = TestServer::spawn().await;
    let aid = board(&ts).await;
    hold_candidates(&ts);
    let mut cids = Vec::new();
    for note in ["a", "b", "c"] {
        let lib = commented_library(note);
        let (s, v) = publish(
            &ts,
            Some(&aid),
            1,
            "<p>2",
            &[("packs/board/lib.js", Some(&lib))],
            true,
        )
        .await;
        assert_eq!(s, 202, "{v}");
        cids.push(v["candidate"]["id"].as_str().unwrap().to_string());
    }
    let list = |query: String| {
        let ts = &ts;
        let aid = aid.clone();
        async move {
            let (s, v) = send(
                ts.authed(
                    ts.client
                        .get(format!("{}/api/artifacts/{aid}/candidates{query}", ts.base)),
                ),
            )
            .await;
            assert_eq!(s, 200, "{v}");
            let ids: Vec<String> = v["candidates"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| c["id"].as_str().unwrap().to_string())
                .collect();
            (ids, v["next_cursor"].as_str().map(str::to_string))
        }
    };
    let (page, next) = list("?limit=2".into()).await;
    assert_eq!(page, [cids[2].clone(), cids[1].clone()]);
    let (page, last) = list(format!("?limit=2&cursor={}", next.unwrap())).await;
    assert_eq!((page, last), (vec![cids[0].clone()], None));
    // The newest refused and its files dropped; the oldest published.
    ts.store
        .refuse_candidate(&AuditCtx::DAEMON, &cids[2], "tests_failed", None, None)
        .unwrap();
    let later = clax_core::time::stamp(ts.store.now_utc() + chrono::Duration::days(1));
    ts.store.drop_refused_candidates(&later).unwrap();
    assert_eq!(settle_now(&ts, &cids[0]).await.version_n, Some(2));
    let (page, _) = list("?kept=true".into()).await;
    assert_eq!(page, [cids[1].clone()]);
    let (page, _) = list(String::new()).await;
    assert_eq!(page.len(), 3);
    let (s, v) = send(
        ts.authed(
            ts.client
                .get(format!("{}/api/artifacts/{aid}/candidates?nope=1", ts.base)),
        ),
    )
    .await;
    assert_eq!((s, code(&v)), (400, "invalid_query"));
}

/// A publish sent again with its Idempotency-Key while the candidate its
/// first sending proposed checks names that candidate (no second one is
/// proposed, nothing more is charged), and once that candidate is
/// published the key answers its version.
#[tokio::test]
async fn a_publish_sent_again_with_its_key_names_the_candidate_it_proposed() {
    let ts = TestServer::spawn_on("0.0.0.0".parse().unwrap(), |_| {}).await;
    let sam = ts.connect_person("Sam", "clax:collaborator").await;
    let sid = sam.register("claude", "sam-key").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let send = |path: String, body: Value, headers: Vec<(&'static str, String)>| {
        let sam = &sam;
        let sid = sid.clone();
        async move {
            let mut headers = headers;
            headers.push(("x-clax-session", sid));
            let res = sam
                .call(clax_testkit::Call {
                    method: "POST",
                    path: &path,
                    authorization: Some(format!("Clax-Grant {}", sam.access())),
                    body: Some(serde_json::to_vec(&body).unwrap()),
                    headers,
                    ..Default::default()
                })
                .await;
            let status = res.status().as_u16();
            (status, res.json::<Value>().await.unwrap_or(Value::Null))
        }
    };
    let mut files = board_files(&[]);
    files["index.html"] = json!({"content": "<p>1"});
    let (s, v) = send(
        "/api/artifacts".into(),
        json!({"title": "Board", "files": files}),
        Vec::new(),
    )
    .await;
    assert_eq!(s, 201, "{v}");
    let aid = v["artifact"]["id"].as_str().unwrap().to_string();
    hold_candidates(&ts);
    let lib = commented_library("keyed");
    let mut files = board_files(&[("packs/board/lib.js", Some(&lib))]);
    files["index.html"] = json!({"content": "<p>2"});
    let body = json!({"if_version": 1, "files": files});
    let keyed = || {
        vec![
            ("idempotency-key", "publish-once".to_string()),
            ("prefer", "respond-async".to_string()),
        ]
    };
    let path = format!("/api/artifacts/{aid}/versions");
    let (s, first) = send(path.clone(), body.clone(), keyed()).await;
    assert_eq!(s, 202, "{first}");
    let (s, again) = send(path.clone(), body.clone(), keyed()).await;
    assert_eq!(s, 202, "{again}");
    assert_eq!(again["candidate"]["id"], first["candidate"]["id"]);
    let id = ArtifactId::parse(&aid).unwrap();
    assert_eq!(ts.store.candidates_of(&id).unwrap().len(), 1);
    let cid = first["candidate"]["id"].as_str().unwrap().to_string();
    assert_eq!(settle_now(&ts, &cid).await.version_n, Some(2));
    let (s, done) = send(path, body, keyed()).await;
    assert_eq!(s, 201, "{done}");
    assert_eq!(done["version"]["n"], 2);
    assert_eq!(ts.store.candidates_of(&id).unwrap().len(), 1);
}

/// A run parked on its candidate when the daemon stops goes on in the
/// next: its start settles the candidate, which answers the call and
/// wakes the run.
#[tokio::test(flavor = "multi_thread")]
async fn a_run_waiting_on_its_candidate_goes_on_after_a_restart() {
    let (ts, fake, aid) = bot_board(vec![
        Turn::script("tu_1", "Note the library", &commenting_script()),
        Turn::finish("Noted the library."),
    ])
    .await;
    hold_candidates(&ts);
    let rid = send_to_claxbot(&ts, &aid).await;
    run_when(&ts, &rid, "the run parks", parked).await;
    assert_eq!(
        candidates_of_run(&ts, &aid, &rid)[0].state,
        CandidateState::Checking
    );
    let next = ts.reopened_with(driving).await;
    drop(ts);
    let done = run_when(&next, &rid, "the run finishes", |r| r.status.is_terminal()).await;
    assert_eq!(
        done.status,
        clax_store::bot_runs::RunStatus::Finished,
        "{done:?}"
    );
    assert_eq!(current(&next, &aid), 2);
    assert_eq!(candidates_of_run(&next, &aid, &rid).len(), 1);
    assert_eq!(publish_row(&next, &rid).result(), &json!({"version": 2}));
    assert_eq!(fake.left(), 0);
}

/// A settle by [`clax_server::candidates::Checker::settle_due`] dropped
/// part way (the Worker's alarm drops its timed work when ClaxBot's drive
/// ends first) gives the candidate up: the next `settle_due` settles it.
#[tokio::test(flavor = "multi_thread")]
async fn a_settle_dropped_part_way_leaves_the_candidate_to_the_next() {
    use futures::future::{Either, select};
    let ts = TestServer::spawn().await;
    let aid = board(&ts).await;
    let checker = clax_server::candidates::install(&ts.state);
    hold_candidates(&ts);
    let gated = gate(&ts);
    let lib = commented_library("dropped");
    let (s, v) = publish(
        &ts,
        Some(&aid),
        1,
        "<p>2",
        &[("packs/board/lib.js", Some(&lib))],
        true,
    )
    .await;
    assert_eq!(s, 202, "{v}");
    let cid = v["candidate"]["id"].as_str().unwrap().to_string();
    assert!(!checker.settling(&cid));
    // The settle reaches the candidate's cases, and is dropped there.
    let first = Box::pin(checker.settle_due());
    let started = Box::pin(clax_testkit::until("the cases start", || async {
        (gated.started() > 0).then_some(())
    }));
    match select(first, started).await {
        Either::Left(_) => panic!("the settle ended with its cases held"),
        Either::Right(((), first)) => {
            assert!(checker.settling(&cid), "held while it settles");
            drop(first);
        }
    }
    assert!(!checker.settling(&cid), "the dropped settle gave it up");
    gated.open();
    assert!(!checker.settle_due().await, "nothing is left checking");
    let cand = ts.store.candidate(&cid).unwrap().unwrap();
    assert_eq!(cand.state, CandidateState::Published);
    assert_eq!(current(&ts, &aid), 2);
}
