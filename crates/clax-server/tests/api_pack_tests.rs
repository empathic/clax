//! A pack's tests as a check of proposed versions over HTTP
//! (`clax_server::pack_tests`, `clax_server::packs`; the Pack API
//! reference, 9.2): a publish that brings a pack waits on its cases and is
//! published when they pass, refused `check_failed` naming `packs:<pack>`
//! when one fails; a pack the clax already carries, or one already passed
//! on this build, runs nothing; an invalid pack is refused `invalid_pack`
//! before anything is proposed; the suite's compute is charged to the
//! publisher on the pack's tests line; and a pack no proposal judged (a
//! creation, a new build) binds into no new run until its suite, run once
//! in the background, passes.

use clax_core::ArtifactId;
use clax_core::packs::Bindable;
use clax_core::working::{Clock, SystemClock};
use clax_pack::{Observed, ValidPack, judge_case};
use clax_server::pack_tests::{CaseResults, PackTests, SandboxTests, Tests, daemon_build};
use clax_server::packs::PackCheck;
use clax_store::candidates::{CandidateState, CheckState};
use clax_store::pack_tests::TestStatus;
use clax_testkit::TestServer;
use clax_testkit::packs::{BOARD_HASH, board_file, board_files};
use reqwest::Method;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

async fn send(r: reqwest::RequestBuilder) -> (u16, Value) {
    let res = r.send().await.unwrap();
    let status = res.status().as_u16();
    (status, res.json().await.unwrap_or(Value::Null))
}

fn authed(ts: &TestServer, m: Method, path: &str) -> reqwest::RequestBuilder {
    ts.authed(ts.client.request(m, format!("{}{path}", ts.base)))
}

fn code(v: &Value) -> &str {
    v["error"]["code"].as_str().unwrap_or_default()
}

/// The board clax's `move-to-doing` case expecting the card in `Done`,
/// which `board.move` does not answer: it fails.
fn broken_case() -> String {
    let text = board_file("packs/board/cases/move-to-doing.json");
    let from = r#""result": { "id": "c1", "title": "Write the spec", "column": "Doing" }"#;
    assert!(text.contains(from));
    text.replacen(
        from,
        r#""result": { "id": "c1", "title": "Write the spec", "column": "Done" }"#,
        1,
    )
}

/// The board clax's `lib.js` with a comment added: another hash, the same
/// behaviour.
fn commented_library() -> String {
    format!(
        "// Moved cards keep their title.\n{}",
        board_file("packs/board/lib.js")
    )
}

/// A page of one file, declaring its root contract: created.
async fn create_page(ts: &TestServer) -> String {
    let body = json!({"contract": "clax@1.0", "title": "Board",
                      "files": {"index.html": {"content": "<p>0"}}});
    let (s, v) = send(authed(ts, Method::POST, "/api/artifacts").json(&body)).await;
    assert_eq!(s, 201, "{v}");
    v["artifact"]["id"].as_str().unwrap().to_string()
}

/// The board clax, its page `page`, `edits` made: created (`aid` `None`)
/// or published over `if_version`.
async fn publish(
    ts: &TestServer,
    aid: Option<&str>,
    if_version: u32,
    page: &str,
    edits: &[(&str, Option<&str>)],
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
    send(authed(ts, Method::POST, &path).json(&body)).await
}

/// A runner that counts the suites it starts (a run of a pack's first
/// library test), over `inner`; each case said to use `compute` MiB·ms
/// when it is set.
struct Counting<T> {
    inner: T,
    runs: AtomicUsize,
    compute: Option<i64>,
    /// The person each suite was run for.
    persons: std::sync::Mutex<Vec<Option<String>>>,
}

impl<T> Counting<T> {
    fn runs(&self) -> usize {
        self.runs.load(Ordering::SeqCst)
    }

    fn persons(&self) -> Vec<Option<String>> {
        self.persons.lock().unwrap().clone()
    }
}

#[async_trait::async_trait]
impl<T: PackTests> PackTests for Counting<T> {
    fn build(&self) -> String {
        self.inner.build()
    }

    async fn run(
        &self,
        pack: &ValidPack,
        packs: &[ValidPack],
        names: &[String],
        person: Option<&str>,
    ) -> (CaseResults, i64) {
        let first = pack.cases.iter().find(|(_, c)| c.test().is_some());
        if first.is_some_and(|(n, _)| names.first() == Some(n)) {
            self.runs.fetch_add(1, Ordering::SeqCst);
            self.persons
                .lock()
                .unwrap()
                .push(person.map(str::to_string));
        }
        let (out, used) = self.inner.run(pack, packs, names, person).await;
        match self.compute {
            Some(c) => {
                let n = i64::try_from(out.len()).unwrap();
                (out, c * n)
            }
            None => (out, used),
        }
    }
}

/// A publish's deadline as the daemon's default (`AppState::publish_timeout`).
const PUBLISH_TIMEOUT: Duration = Duration::from_secs(120);

/// Installs on `ts`'s store a daemon's packs' check and tests whose cases
/// `runner` runs, each said to use `compute` MiB·ms when it is set.
fn install<T: PackTests + 'static>(
    ts: &TestServer,
    runner: T,
    compute: Option<i64>,
) -> (Arc<Counting<T>>, Tests) {
    let on: Arc<dyn Clock> = Arc::new(SystemClock);
    let counting = Arc::new(Counting {
        inner: runner,
        runs: AtomicUsize::new(0),
        compute,
        persons: std::sync::Mutex::new(Vec::new()),
    });
    let tests = Tests::new(counting.clone(), &ts.store, on, PUBLISH_TIMEOUT);
    ts.store.register_check(Arc::new(tests.clone()));
    let check = PackCheck::for_daemon().with_tests(tests.clone());
    ts.store.set_version_check(Arc::new(check));
    (counting, tests)
}

fn current(ts: &TestServer, aid: &str) -> u32 {
    ts.store
        .get_artifact(&ArtifactId::parse(aid).unwrap())
        .unwrap()
        .unwrap()
        .current_version
}

fn candidates(ts: &TestServer, aid: &str) -> Vec<clax_store::candidates::Candidate> {
    ts.store
        .candidates_of(&ArtifactId::parse(aid).unwrap())
        .unwrap()
}

#[tokio::test]
async fn a_publish_that_brings_a_pack_waits_on_its_tests_and_a_failing_case_refuses_it() {
    let ts = TestServer::spawn().await;
    let (suites, _) = install(&ts, SandboxTests::for_daemon(), None);
    let aid = create_page(&ts).await;
    // The reference's example clax published over the page: its two cases
    // run, pass, and the version carries the pack.
    let (s, v) = publish(&ts, Some(&aid), 1, "<p>1", &[]).await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(suites.runs(), 1);
    let id = ArtifactId::parse(&aid).unwrap();
    let packs = ts.store.version_packs(&id, 2).unwrap();
    assert_eq!(
        (packs[0].name.as_str(), packs[0].hash.as_str()),
        ("board", BOARD_HASH)
    );
    let cands = candidates(&ts, &aid);
    assert_eq!(cands.len(), 1);
    assert_eq!(cands[0].state, CandidateState::Published);
    let checks = ts.store.candidate_checks(&cands[0].id).unwrap();
    assert_eq!(checks.len(), 1);
    assert_eq!(
        (checks[0].name.as_str(), checks[0].state),
        ("packs:board", CheckState::Passed)
    );
    assert_eq!(
        checks[0].detail,
        json!({"pack": "board", "hash": BOARD_HASH, "build": daemon_build(),
               "passed": 2, "total": 2, "failed": [], "inconclusive": []})
    );
    let kept = ts
        .store
        .pack_test_result(BOARD_HASH, "1.0", &daemon_build())
        .unwrap()
        .unwrap();
    assert_eq!(kept.status, TestStatus::Passed);
    // The page alone, the pack carried: nothing due, nothing proposed.
    let (s, v) = publish(&ts, Some(&aid), 2, "<p>2", &[]).await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(suites.runs(), 1);
    assert_eq!(candidates(&ts, &aid).len(), 1);
    // A case that fails: refused check_failed, naming the check; the
    // check's detail names the case, the kept report what it got.
    let broken = broken_case();
    let edit = [(
        "packs/board/cases/move-to-doing.json",
        Some(broken.as_str()),
    )];
    let (s, v) = publish(&ts, Some(&aid), 3, "<p>4", &edit).await;
    assert_eq!((s, code(&v)), (400, "check_failed"), "{v}");
    assert!(
        v["error"]["message"]
            .as_str()
            .unwrap()
            .contains("packs:board"),
        "{v}"
    );
    assert_eq!(suites.runs(), 2);
    assert_eq!(current(&ts, &aid), 3, "nothing written");
    let refused = &candidates(&ts, &aid)[0];
    assert_eq!(refused.state, CandidateState::Refused);
    let check = &ts.store.candidate_checks(&refused.id).unwrap()[0];
    assert_eq!(check.state, CheckState::Failed);
    assert_eq!(check.detail["failed"], json!(["move-to-doing"]));
    assert!(check.detail.get("cases").is_none(), "no case values");
    let hash = check.detail["hash"].as_str().unwrap();
    let kept = ts
        .store
        .pack_test_result(hash, "1.0", &daemon_build())
        .unwrap()
        .unwrap();
    assert_eq!(kept.status, TestStatus::Failed);
    assert_eq!(
        kept.report["cases"][0]["got"],
        json!({"result": {"id": "c1", "title": "Write the spec", "column": "Doing"}})
    );
    // The same files again: refused from the kept result, nothing run.
    let (s, v) = publish(&ts, Some(&aid), 3, "<p>4", &edit).await;
    assert_eq!((s, code(&v)), (400, "check_failed"), "{v}");
    assert_eq!(suites.runs(), 2);
    // A changed lib.js is another hash: its cases run again, and pass.
    let lib = commented_library();
    let edit = [("packs/board/lib.js", Some(lib.as_str()))];
    let (s, v) = publish(&ts, Some(&aid), 3, "<p>5", &edit).await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(suites.runs(), 3);
    assert_eq!(current(&ts, &aid), 4);
    // Another clax bringing that passed hash runs nothing.
    let other = create_page(&ts).await;
    let (s, v) = publish(&ts, Some(&other), 1, "<p>1", &edit).await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(suites.runs(), 3);
    assert!(candidates(&ts, &other).is_empty());
}

/// An invalid pack is refused `invalid_pack` with its refusals, before
/// anything is proposed: no candidate, no case run.
#[tokio::test]
async fn an_invalid_pack_is_refused_before_anything_is_proposed() {
    let ts = TestServer::spawn().await;
    let (suites, _) = install(&ts, SandboxTests::for_daemon(), None);
    let aid = create_page(&ts).await;
    let (s, v) = publish(
        &ts,
        Some(&aid),
        1,
        "<p>1",
        &[("packs/board/surface.d.ts", None)],
    )
    .await;
    assert_eq!((s, code(&v)), (400, "invalid_pack"), "{v}");
    assert_eq!(
        v["error"]["refusals"][0]["file"], "packs/board/surface.d.ts",
        "{v}"
    );
    assert_eq!(current(&ts, &aid), 1);
    assert!(candidates(&ts, &aid).is_empty());
    assert_eq!(suites.runs(), 0);
    // A creation is no proposal, and its packs pass the static check
    // alike.
    let (s, v) = publish(&ts, None, 0, "<p>1", &[("packs/board/surface.d.ts", None)]).await;
    assert_eq!((s, code(&v)), (400, "invalid_pack"), "{v}");
}

/// The compute each case is said to use in [`a_suite_is_charged_to_its_publisher_once`]:
/// two seconds of CPU at 64 MiB.
const COMPUTE: i64 = 128_000;

/// A suite's compute is the check's cost on the pack's tests line,
/// charged to the person the publish acts for; a passed pack published
/// again runs nothing and is charged nothing.
#[tokio::test]
async fn a_suite_is_charged_to_its_publisher_once() {
    let ts = TestServer::spawn().await;
    let (suites, _) = install(&ts, SandboxTests::for_daemon(), Some(COMPUTE));
    let aid = create_page(&ts).await;
    let (s, v) = publish(&ts, Some(&aid), 1, "<p>1", &[]).await;
    assert_eq!(s, 201, "{v}");
    let rows = |ts: &TestServer| -> Vec<(String, i64)> {
        ts.store
            .usage_rows("*owner", ts.store.now_utc())
            .unwrap()
            .into_iter()
            .filter(|r| r.line == "tests.compute.board")
            .map(|r| (r.person, r.qty))
            .collect()
    };
    assert_eq!(rows(&ts), [("*owner".to_string(), 2 * COMPUTE)]);
    // Its cases ran for the person it is charged to.
    assert_eq!(suites.persons(), [Some("*owner".to_string())]);
    let check = &ts
        .store
        .candidate_checks(&candidates(&ts, &aid)[0].id)
        .unwrap()[0];
    assert!(check.cost.is_some(), "{check:?}");
    // Published again unchanged: nothing run, nothing charged.
    let (s, v) = publish(&ts, Some(&aid), 2, "<p>2", &[]).await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(suites.runs(), 1);
    assert_eq!(rows(&ts).len(), 1);
}

/// A runner on another build whose every library test fails: what a new
/// build of Clax that breaks the board pack would answer.
struct FailsOn(&'static str);

#[async_trait::async_trait]
impl PackTests for FailsOn {
    fn build(&self) -> String {
        self.0.to_string()
    }

    async fn run(
        &self,
        pack: &ValidPack,
        _packs: &[ValidPack],
        names: &[String],
        _person: Option<&str>,
    ) -> (CaseResults, i64) {
        let out = pack
            .cases
            .iter()
            .filter(|(name, _)| names.contains(name))
            .filter_map(|(name, case)| case.test().map(|t| (name, t)))
            .map(|(name, case)| {
                let o = Observed {
                    outcome: Ok(json!("not what any case expects")),
                    documents: case.documents.clone(),
                    logs: Vec::new(),
                    inconclusive: None,
                };
                (name.clone(), judge_case(case, &o), o)
            })
            .collect();
        (out, 0)
    }
}

/// A creation is no proposal: its packs run no test, and bind into no new
/// run until a suite passes. On a build with no result, the first request
/// that asks starts the suite once in the background, and meanwhile the
/// pack is undecided; once it fails there, it stays out and nothing runs
/// again.
#[tokio::test]
async fn a_pack_no_proposal_judged_is_decided_once_in_the_background() {
    let ts = TestServer::spawn().await;
    let (suites, tests) = install(&ts, FailsOn("0.0.0+lib.1+next"), None);
    let (s, v) = publish(&ts, None, 0, "<p>1", &[]).await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(suites.runs(), 0, "a creation runs no test");
    let id = ArtifactId::parse(v["artifact"]["id"].as_str().unwrap()).unwrap();
    let pack = ts.store.version_packs(&id, 1).unwrap().remove(0);
    assert_eq!(pack.hash, BOARD_HASH);
    assert_eq!(
        ts.store.pack_tests_build().as_deref(),
        Some("0.0.0+lib.1+next")
    );
    assert_eq!(
        ts.store.pack_bindable(&id, 1, &pack).unwrap(),
        Bindable::Undecided
    );
    assert_eq!(
        ts.store.pack_bindable(&id, 1, &pack).unwrap(),
        Bindable::Undecided
    );
    let kept = clax_testkit::until("the suite on the new build", || async {
        ts.store
            .pack_test_result(&pack.hash, &pack.clax_pack, "0.0.0+lib.1+next")
            .unwrap()
    })
    .await;
    assert_eq!(kept.status, TestStatus::Failed);
    clax_testkit::until("the suite to end", || async {
        (!tests.deciding(&pack.hash, "0.0.0+lib.1+next")).then_some(())
    })
    .await;
    assert_eq!(suites.runs(), 1);
    assert_eq!(
        ts.store.pack_bindable(&id, 1, &pack).unwrap(),
        Bindable::Failed
    );
    assert_eq!(suites.runs(), 1);
    // Charged to whoever answers for the clax: the owner, on a person's
    // own Clax (nothing here, the runner measures no compute).
}

/// A daemon installs the packs' version check and tests as `clax serve`
/// does: a clax that lists a pack is published on it, its results kept
/// under this build.
#[tokio::test]
async fn the_daemon_installs_the_packs_check_and_tests() {
    let ts = TestServer::spawn().await;
    assert_eq!(
        ts.store.pack_tests_build().as_deref(),
        Some(daemon_build().as_str())
    );
    let (s, v) = publish(&ts, None, 0, "<p>1", &[]).await;
    assert_eq!(s, 201, "{v}");
}
