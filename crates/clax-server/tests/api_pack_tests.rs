//! A version is published only when its packs pass their cases
//! (`clax_server::pack_tests`; the Pack API reference, 9.2): the board
//! clax publishes, a copy with a failing case is refused `tests_failed`
//! naming it, an undecided suite `tests_inconclusive` until the person who
//! answers for the clax accepts it (`PUT /api/artifacts/<id>/pack-tests/<hash>`),
//! results are kept by hash and build so an unchanged pack runs nothing
//! again, a hosted daemon tests packs as a local one does, and only a hash
//! whose tests passed on this build is bound into a run.

use clax_core::ArtifactId;
use clax_core::packs::{Bindable, VersionCheck};
use clax_core::working::{Clock, ManualClock, SystemClock};
use clax_pack::{Observed, ValidPack, judge_case};
use clax_server::pack_tests::{CaseResults, PackTests, SandboxTests, Tests, daemon_build};
use clax_server::packs::PackCheck;
use clax_store::pack_tests::TestStatus;
use clax_testkit::TestServer;
use clax_testkit::hosted::Hosted;
use clax_testkit::packs::{BOARD, BOARD_HASH, board_files};
use reqwest::Method;
use reqwest::header::{COOKIE, ORIGIN};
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
    let text = BOARD
        .iter()
        .find(|(p, _)| *p == "packs/board/cases/move-to-doing.json")
        .unwrap()
        .1;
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
    let text = BOARD
        .iter()
        .find(|(p, _)| *p == "packs/board/lib.js")
        .unwrap()
        .1;
    format!("// Moved cards keep their title.\n{text}")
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
/// library test) and the cases it runs, over `inner`, advancing `clock` by
/// `step` seconds a case.
struct Counting<T> {
    inner: T,
    runs: AtomicUsize,
    cases: AtomicUsize,
    clock: Option<(Arc<ManualClock>, i64)>,
}

impl<T> Counting<T> {
    fn runs(&self) -> usize {
        self.runs.load(Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl<T: PackTests> PackTests for Counting<T> {
    fn build(&self) -> String {
        self.inner.build()
    }

    async fn run(&self, pack: &ValidPack, packs: &[ValidPack], names: &[String]) -> CaseResults {
        let first = pack.cases.iter().find(|(_, c)| c.test().is_some());
        if first.is_some_and(|(n, _)| names.first() == Some(n)) {
            self.runs.fetch_add(1, Ordering::SeqCst);
        }
        self.cases.fetch_add(names.len(), Ordering::SeqCst);
        let out = self.inner.run(pack, packs, names).await;
        if let Some((clock, step)) = &self.clock {
            clock.advance(*step);
        }
        out
    }
}

/// A sandbox that runs out of CPU on every case, twice: every case is
/// undecided.
struct OutOfCpu;

#[async_trait::async_trait]
impl PackTests for OutOfCpu {
    fn build(&self) -> String {
        daemon_build()
    }

    async fn run(&self, pack: &ValidPack, _packs: &[ValidPack], names: &[String]) -> CaseResults {
        let why = "ran out of CPU (2000 ms) twice";
        pack.cases
            .iter()
            .filter(|(name, _)| names.contains(name))
            .filter_map(|(name, case)| case.test().map(|t| (name, t)))
            .map(|(name, case)| {
                let o = Observed {
                    outcome: Err(("unavailable".into(), why.into())),
                    documents: case.documents.clone(),
                    logs: Vec::new(),
                    inconclusive: Some(why.into()),
                };
                (name.clone(), judge_case(case, &o), o)
            })
            .collect()
    }
}

/// A publish's deadline as the daemon's default (`AppState::publish_timeout`).
const PUBLISH_TIMEOUT: Duration = Duration::from_secs(120);

/// Installs on `ts`'s store a daemon's check whose cases `runner` runs, on
/// the system clock.
fn install<T: PackTests + 'static>(ts: &TestServer, runner: T) -> Arc<Counting<T>> {
    install_on(ts, runner, None)
}

/// [`install`] on `clock`, advanced `step` seconds a case.
fn install_on<T: PackTests + 'static>(
    ts: &TestServer,
    runner: T,
    clock: Option<(Arc<ManualClock>, i64)>,
) -> Arc<Counting<T>> {
    let on: Arc<dyn Clock> = match &clock {
        Some((c, _)) => c.clone(),
        None => Arc::new(SystemClock),
    };
    let counting = Arc::new(Counting {
        inner: runner,
        runs: AtomicUsize::new(0),
        cases: AtomicUsize::new(0),
        clock,
    });
    let tests = Tests::new(counting.clone(), &ts.store, on, PUBLISH_TIMEOUT);
    let check = PackCheck::for_daemon().with_tests(tests);
    ts.store.set_version_check(Arc::new(check));
    counting
}

fn current(ts: &TestServer, aid: &str) -> u32 {
    ts.store
        .get_artifact(&ArtifactId::parse(aid).unwrap())
        .unwrap()
        .unwrap()
        .current_version
}

#[tokio::test]
async fn the_board_publishes_and_a_failing_case_is_refused_naming_it_until_the_pack_is_fixed() {
    let ts = TestServer::spawn().await;
    let suites = install(&ts, SandboxTests::for_daemon());
    // The reference's example clax publishes: its two cases pass.
    let (s, v) = publish(&ts, None, 0, "<p>1", &[]).await;
    assert_eq!(s, 201, "{v}");
    let aid = v["artifact"]["id"].as_str().unwrap().to_string();
    assert_eq!(suites.runs(), 1);
    let kept = ts
        .store
        .pack_test_result(BOARD_HASH, "1.0", &daemon_build())
        .unwrap()
        .unwrap();
    assert_eq!(kept.status, TestStatus::Passed);
    assert_eq!(
        (&kept.report["passed"], &kept.report["total"]),
        (&json!(2), &json!(2))
    );
    // The page alone, the pack carried: checked again from the kept
    // result, nothing run.
    let (s, v) = publish(&ts, Some(&aid), 1, "<p>2", &[]).await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(suites.runs(), 1);
    // The pack again, unchanged: nothing run.
    let (s, v) = publish(&ts, Some(&aid), 2, "<p>3", &[]).await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(suites.runs(), 1);
    // A case that fails: 400 tests_failed, naming the pack and the case
    // with what was expected, what came back and the documents' difference.
    let broken = broken_case();
    let edit = [(
        "packs/board/cases/move-to-doing.json",
        Some(broken.as_str()),
    )];
    let (s, v) = publish(&ts, Some(&aid), 3, "<p>4", &edit).await;
    assert_eq!((s, code(&v)), (400, "tests_failed"), "{v}");
    assert_eq!(suites.runs(), 2);
    let e = &v["error"];
    assert_eq!(
        e["message"],
        "packs/board: 1 of 2 tests failed (move-to-doing)"
    );
    let pack = &e["packs"][0];
    assert_eq!(
        (
            &pack["pack"],
            &pack["passed"],
            &pack["total"],
            &pack["build"]
        ),
        (
            &json!("board"),
            &json!(1),
            &json!(2),
            &json!(daemon_build())
        )
    );
    assert!(pack.get("accept").is_none(), "{v}");
    let cases = pack["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 1, "a passing case is not listed: {v}");
    let case = &cases[0];
    assert_eq!(
        (&case["name"], &case["test"], &case["status"]),
        (
            &json!("move-to-doing"),
            &json!("board.move"),
            &json!("failed")
        )
    );
    assert_eq!(
        case["expected"],
        json!({"result": {"id": "c1", "title": "Write the spec", "column": "Done"}})
    );
    assert_eq!(
        case["got"],
        json!({"result": {"id": "c1", "title": "Write the spec", "column": "Doing"}})
    );
    assert!(
        case["documents"]["differ"].as_array().unwrap().is_empty(),
        "the documents are as expected: {v}"
    );
    // Nothing written: the previous version stays current.
    assert_eq!(current(&ts, &aid), 3);
    // The same files again: refused from the kept result, nothing run.
    let (s, v) = publish(&ts, Some(&aid), 3, "<p>4", &edit).await;
    assert_eq!((s, code(&v)), (400, "tests_failed"), "{v}");
    assert_eq!(v["error"]["packs"][0]["cases"][0]["name"], "move-to-doing");
    assert_eq!(suites.runs(), 2);
    // A case whose documents differ names them.
    let docs = broken_case().replace(
        r#""Doing": { "position": 1, "wip_limit": 2, "revision": 1 }"#,
        r#""Doing": { "position": 1, "wip_limit": 2 }"#,
    );
    let docs = docs.replacen(r#""column": "Done" }"#, r#""column": "Doing" }"#, 1);
    let edit = [("packs/board/cases/move-to-doing.json", Some(docs.as_str()))];
    let (s, v) = publish(&ts, Some(&aid), 3, "<p>4", &edit).await;
    assert_eq!((s, code(&v)), (400, "tests_failed"), "{v}");
    let differ = &v["error"]["packs"][0]["cases"][0]["documents"]["differ"];
    assert_eq!(differ[0]["path"], "columns/Doing", "{v}");
    assert_eq!(differ[0]["got"]["revision"], 1, "{v}");
    assert_eq!(suites.runs(), 3);
    // A changed lib.js is another hash: its cases run again, and pass.
    let lib = commented_library();
    let edit = [("packs/board/lib.js", Some(lib.as_str()))];
    let (s, v) = publish(&ts, Some(&aid), 3, "<p>5", &edit).await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(suites.runs(), 4);
    assert_eq!(current(&ts, &aid), 4);
}

/// What ClaxBot's `draft.publish` answers a script for a version whose
/// case fails: `tests_failed`, the code first in its text, the case on a
/// line of its own.
#[tokio::test(flavor = "multi_thread")]
async fn a_script_is_told_the_failing_case_within_its_text() {
    let ts = TestServer::spawn().await;
    let (s, v) = publish(&ts, None, 0, "<p>1", &[]).await;
    assert_eq!(s, 201, "{v}");
    let id = ArtifactId::parse(v["artifact"]["id"].as_str().unwrap()).unwrap();
    let broken = broken_case();
    let mut files = board_files(&[(
        "packs/board/cases/move-to-doing.json",
        Some(broken.as_str()),
    )]);
    files["index.html"] = json!({"content": "<p>2"});
    let req: clax_core::publish::PublishRequest =
        serde_json::from_value(json!({"if_version": 1, "files": files})).unwrap();
    let e = ts
        .store
        .publish_version_async(
            &clax_core::audit::AuditCtx::DAEMON,
            &id,
            clax_core::publish::validate(req).unwrap(),
            None,
        )
        .await
        .unwrap_err();
    let h = clax_bot::host::host_error(&e);
    assert_eq!(h.code, "tests_failed", "{h:?}");
    let mut lines = h.message.lines();
    assert_eq!(
        lines.next(),
        Some("tests_failed: packs/board: 1 of 2 tests did not pass (move-to-doing)")
    );
    let line = lines.next().unwrap();
    assert!(
        line.starts_with("board/move-to-doing: expected result {")
            && line.contains(r#""column":"Done""#)
            && line.contains(", got result {")
            && line.contains(r#""column":"Doing""#),
        "{line}"
    );
    assert_eq!(current(&ts, id.as_str()), 1);
}

#[tokio::test]
async fn an_undecided_suite_is_refused_until_the_owner_accepts_it_and_is_recorded() {
    let ts = TestServer::spawn().await;
    let suites = install(&ts, OutOfCpu);
    let (s, v) = publish(&ts, None, 0, "<p>1", &[]).await;
    assert_eq!((s, code(&v)), (409, "tests_inconclusive"), "{v}");
    assert_eq!(suites.runs(), 1);
    // A new clax has nothing to accept them on: no accept route, and the
    // message says how to go on.
    assert!(v["error"]["packs"][0].get("accept").is_none(), "{v}");
    assert!(
        v["error"]["message"]
            .as_str()
            .unwrap()
            .ends_with(clax_server::pack_tests::NEW_CLAX),
        "{v}"
    );
    // So: make the clax without the pack, then list it.
    let (s, v) = publish(
        &ts,
        None,
        0,
        "<p>1",
        &[("clax.json", Some(r#"{"capabilities": {"db": {}}}"#))],
    )
    .await;
    assert_eq!(s, 201, "{v}");
    let aid = v["artifact"]["id"].as_str().unwrap().to_string();
    let (s, v) = publish(&ts, Some(&aid), 1, "<p>2", &[]).await;
    assert_eq!((s, code(&v)), (409, "tests_inconclusive"), "{v}");
    assert_eq!(suites.runs(), 2, "an undecided suite runs again");
    let e = &v["error"];
    assert_eq!(
        e["message"],
        "packs/board: 2 of 2 tests could not be decided (move-archived, move-to-doing)"
    );
    let pack = &e["packs"][0];
    let path = format!("/api/artifacts/{aid}/pack-tests/{BOARD_HASH}");
    assert_eq!(pack["accept"], json!({"method": "PUT", "path": path}));
    let case = &pack["cases"][0];
    assert_eq!(
        (&case["status"], &case["why"]),
        (
            &json!("inconclusive"),
            &json!("ran out of CPU (2000 ms) twice")
        )
    );
    assert_eq!(current(&ts, &aid), 1);
    // The owner accepts the undecided result for this hash and build.
    let (s, v) = send(authed(&ts, Method::PUT, &path)).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(
        (
            &v["accepted"]["hash"],
            &v["accepted"]["build"],
            &v["accepted"]["by"]
        ),
        (&json!(BOARD_HASH), &json!(daemon_build()), &json!("owner"))
    );
    let rec = ts
        .store
        .events_after(0, 10_000)
        .unwrap()
        .into_iter()
        .rev()
        .find(|e| e.kind == "artifact.update")
        .unwrap();
    let body: Value = serde_json::from_str(&rec.body).unwrap();
    assert_eq!(
        body["fields"]["pack_tests"],
        json!({"hash": BOARD_HASH, "build": daemon_build(), "accept": true, "by": "owner"})
    );
    // The next publish of the hash passes, running nothing.
    let (s, v) = publish(&ts, Some(&aid), 1, "<p>3", &[]).await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(suites.runs(), 2);
    assert_eq!(current(&ts, &aid), 2);
}

#[tokio::test]
async fn no_agent_page_other_origin_or_person_publishes_anyway_and_a_decided_hash_is_not_accepted()
{
    let ts = TestServer::spawn_on("0.0.0.0".parse().unwrap(), |_| {}).await;
    install(&ts, OutOfCpu);
    let (s, v) = publish(
        &ts,
        None,
        0,
        "<p>1",
        &[("clax.json", Some(r#"{"capabilities": {"db": {}}}"#))],
    )
    .await;
    assert_eq!(s, 201, "{v}");
    let aid = v["artifact"]["id"].as_str().unwrap().to_string();
    let (s, v) = publish(&ts, Some(&aid), 1, "<p>2", &[]).await;
    assert_eq!((s, code(&v)), (409, "tests_inconclusive"), "{v}");
    let path = format!("/api/artifacts/{aid}/pack-tests/{BOARD_HASH}");
    let session = ts.register_session("claude", "pack-tests-h1").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (s, b) = send(authed(&ts, Method::PUT, &path).header("x-clax-session", &session)).await;
    assert_eq!((s, code(&b)), (403, "not_for_agents"), "{b}");
    let (s, b) = send(authed(&ts, Method::PUT, &path).header("x-clax-via", "page")).await;
    assert_eq!((s, code(&b)), (403, "not_for_pages"), "{b}");
    let (s, b) =
        send(authed(&ts, Method::PUT, &path).header(ORIGIN, "http://elsewhere.example")).await;
    assert_eq!((s, code(&b)), (403, "forbidden_origin"), "{b}");
    let sam = ts.connect_person("Sam", "clax:collaborator").await;
    let viewer = ts.store.viewer_of_grant(&sam.grant_id()).unwrap();
    let (s, b) = send(ts.client.put(format!("{}{path}", ts.base)).header(
        COOKIE,
        format!("clax_viewer={}", ts.browser_cookie(&viewer.id)),
    ))
    .await;
    assert_eq!((s, code(&b)), (403, "admin_only"), "{b}");
    let id = ArtifactId::parse(&aid).unwrap();
    assert!(
        !ts.store
            .pack_tests_accepted(&id, BOARD_HASH, &daemon_build())
            .unwrap()
    );
    // A hash whose tests passed on this build is not undecided.
    let ts = TestServer::spawn().await;
    let (s, v) = publish(&ts, None, 0, "<p>1", &[]).await;
    assert_eq!(s, 201, "{v}");
    let aid = v["artifact"]["id"].as_str().unwrap();
    let (s, b) = send(authed(
        &ts,
        Method::PUT,
        &format!("/api/artifacts/{aid}/pack-tests/{BOARD_HASH}"),
    ))
    .await;
    assert_eq!((s, code(&b)), (409, "not_inconclusive"), "{b}");
    // An unknown artifact is not found.
    let (s, b) = send(authed(
        &ts,
        Method::PUT,
        &format!("/api/artifacts/abcdefghjkmn/pack-tests/{BOARD_HASH}"),
    ))
    .await;
    assert_eq!(s, 404, "{b}");
}

/// A hosted daemon checks, tests and records a version's packs as a local
/// one does: the board a member made passes its cases on this build, and
/// a new run binds it; the instance's admin and another person, who did
/// not make it, find no such clax until it is shared with them.
#[tokio::test(flavor = "multi_thread")]
async fn a_hosted_daemon_tests_packs_and_a_new_run_binds_them() {
    let h = Hosted::new("2026-12-01T10:00:00Z", |_| {}).await;
    let admin = h.owner().await;
    let mia = h.person(&admin, "Mia", None).await;
    let bo = h
        .person(&admin, "Bo", Some(json!("clax:collaborator")))
        .await;
    let mut files = board_files(&[]);
    files["index.html"] = json!({"content": "<p>1"});
    let aid = h.made_by(&mia, "Board", files).await.unwrap();
    let kept =
        h.ts.store
            .pack_test_result(BOARD_HASH, "1.0", &daemon_build())
            .unwrap()
            .expect("its cases ran here");
    assert_eq!(kept.status, TestStatus::Passed);
    let read = format!("/api/artifacts/{aid}/packs");
    for (who, b) in [("the admin", &admin), ("Bo", &bo)] {
        let (s, v) = h.api(b, Method::GET, &read, None).await;
        assert_eq!(s, 404, "{who}: {v}");
    }
    let (s, v) = h.api(&mia, Method::GET, &read, None).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["packs"][0]["hash"], BOARD_HASH, "{v}");
    assert_eq!(v["packs"][0]["tests"]["binds"], true, "{v}");
    let id = ArtifactId::parse(&aid).unwrap();
    let (bound, binds) = clax_server::agent_runs::bindable_pack(&h.ts.store, &id, "board")
        .unwrap()
        .expect("the current version carries it");
    assert_eq!((bound.hash.as_str(), binds), (BOARD_HASH, Bindable::Binds));
}

/// A fork of a clax whose undecided pack was accepted carries the
/// acceptance, and runs nothing.
#[tokio::test]
async fn a_fork_carries_an_acceptance() {
    let ts = TestServer::spawn().await;
    let suites = install(&ts, OutOfCpu);
    let (s, v) = publish(
        &ts,
        None,
        0,
        "<p>1",
        &[("clax.json", Some(r#"{"capabilities": {"db": {}}}"#))],
    )
    .await;
    assert_eq!(s, 201, "{v}");
    let aid = v["artifact"]["id"].as_str().unwrap().to_string();
    let (s, v) = publish(&ts, Some(&aid), 1, "<p>2", &[]).await;
    assert_eq!((s, code(&v)), (409, "tests_inconclusive"), "{v}");
    let id = ArtifactId::parse(&aid).unwrap();
    // Accepted on the clax, its version with the pack publishes, and a fork
    // of that version carries the acceptance.
    let path = format!("/api/artifacts/{aid}/pack-tests/{BOARD_HASH}");
    let (s, b) = send(authed(&ts, Method::PUT, &path)).await;
    assert_eq!(s, 200, "{b}");
    let (s, v) = publish(&ts, Some(&aid), 1, "<p>3", &[]).await;
    assert_eq!(s, 201, "{v}");
    let runs = suites.runs();
    let (fork, _) = ts
        .store
        .fork_artifact_async(
            &clax_core::audit::AuditCtx::DAEMON,
            &id,
            Some(2),
            None,
            None,
        )
        .await
        .unwrap();
    let fork = ArtifactId::parse(&fork.id).unwrap();
    assert_eq!(suites.runs(), runs, "nothing run");
    assert!(
        ts.store
            .pack_tests_accepted(&fork, BOARD_HASH, &daemon_build())
            .unwrap()
    );
}

/// The suite ends inside the publish's deadline: on an injected clock, a
/// case that takes the whole budget leaves the next one not started and
/// undecided, and the publish is refused tests_inconclusive naming it.
#[tokio::test]
async fn a_suite_past_its_budget_leaves_its_later_cases_undecided() {
    let clock = Arc::new(ManualClock::at("2026-12-01T10:00:00Z"));
    let ts = TestServer::spawn().await;
    let suites = install_on(
        &ts,
        SandboxTests::for_daemon(),
        Some((clock, PUBLISH_TIMEOUT.as_secs() as i64)),
    );
    let (s, v) = publish(&ts, None, 0, "<p>1", &[]).await;
    assert_eq!((s, code(&v)), (409, "tests_inconclusive"), "{v}");
    assert_eq!(suites.cases.load(Ordering::SeqCst), 1, "one case run");
    let case = &v["error"]["packs"][0]["cases"][0];
    assert_eq!(
        (&case["name"], &case["status"]),
        (&json!("move-to-doing"), &json!("inconclusive")),
        "{v}"
    );
    assert!(
        case["why"]
            .as_str()
            .unwrap()
            .starts_with("not run: the suite outlasted its "),
        "{v}"
    );
}

/// A pushed commit checked again answers from the kept result, whatever its
/// status, and runs nothing; a new one runs.
#[tokio::test]
async fn a_pushed_commit_checked_again_runs_nothing() {
    let ts = TestServer::spawn().await;
    let suites = Arc::new(Counting {
        inner: OutOfCpu,
        runs: AtomicUsize::new(0),
        cases: AtomicUsize::new(0),
        clock: None,
    });
    let check = PackCheck::for_daemon().with_tests(Tests::new(
        suites.clone(),
        &ts.store,
        Arc::new(SystemClock),
        PUBLISH_TIMEOUT,
    ));
    let files: std::collections::BTreeMap<String, Vec<u8>> = BOARD
        .iter()
        .map(|(p, t)| ((*p).to_string(), t.as_bytes().to_vec()))
        .collect();
    let metas = files
        .iter()
        .map(|(p, b)| {
            let meta = clax_core::model::FileMeta {
                content_type: "text/plain".into(),
                size: b.len() as u64,
                sha256: Some(clax_core::audit::sha256_hex(b)),
            };
            (p.clone(), meta)
        })
        .collect();
    let reader = Files(files);
    let id = ArtifactId::generate();
    let packs = vec!["board".to_string()];
    let tree = || clax_core::packs::VersionTree::new(&id, 2, &packs, &metas, &reader);
    for kept in [false, true, true] {
        let e = check.check(&tree().kept_only(kept)).await.unwrap_err();
        assert!(
            matches!(&e, clax_core::CoreError::PackRefused(r) if r.code == "tests_inconclusive"),
            "{e:?}"
        );
        assert_eq!(suites.runs(), 1, "kept_only {kept}");
    }
    check.check(&tree()).await.unwrap_err();
    assert_eq!(suites.runs(), 2, "a new push runs an undecided suite again");
}

struct Files(std::collections::BTreeMap<String, Vec<u8>>);

#[async_trait::async_trait]
impl clax_core::packs::TreeRead for Files {
    async fn read(&self, path: &str) -> clax_core::Result<Option<Vec<u8>>> {
        Ok(self.0.get(path).cloned())
    }
}

/// A malformed hash is a bad request.
#[tokio::test]
async fn a_malformed_hash_is_a_bad_request() {
    let ts = TestServer::spawn().await;
    let (s, v) = publish(&ts, None, 0, "<p>1", &[]).await;
    assert_eq!(s, 201, "{v}");
    let aid = v["artifact"]["id"].as_str().unwrap();
    let (s, b) = send(authed(
        &ts,
        Method::PUT,
        &format!("/api/artifacts/{aid}/pack-tests/sha1:ab"),
    ))
    .await;
    assert_eq!((s, code(&b)), (400, "invalid_args"), "{b}");
}

/// A clax whose `sprints` pack calls the board's library (reference 8.10)
/// publishes: the sprints case runs `board.move` beneath it, among the
/// version's packs, and passes.
#[tokio::test]
async fn a_clax_with_a_pack_that_calls_another_publishes() {
    let ts = TestServer::spawn().await;
    let suites = install(&ts, SandboxTests::for_daemon());
    let docs = r#"{
    "cards": {
      "c1": { "title": "Write the spec", "column": "Backlog" },
      "c2": { "title": "Review", "column": "Doing" }
    },
    "columns": {
      "Backlog": { "position": 0 },
      "Doing": { "position": 1, "wip_limit": 2 },
      "Done": { "position": 2 }
    }
  }"#;
    let after = docs
        .replacen(
            r#""wip_limit": 2 }"#,
            r#""wip_limit": 2, "revision": 1 }"#,
            1,
        )
        .replacen(
            r#""title": "Write the spec", "column": "Backlog""#,
            r#""title": "Write the spec", "column": "Doing""#,
            1,
        );
    let case = format!(
        r#"{{"test": "sprints.start", "documents": {docs}, "args": ["c1"], "expect": {{"result": ["Doing", "Doing"], "documents": {after}}}}}"#
    );
    let edits = [
        (
            "clax.json",
            Some(r#"{"capabilities": {"db": {}}, "bot": {"packs": ["board", "sprints"]}}"#),
        ),
        (
            "packs/sprints/pack.json",
            Some(
                r#"{"clax_pack": "1.0", "needs": {"db": {"read": ["cards"], "write": []}, "packs": {"board": ["move"]}}}"#,
            ),
        ),
        (
            "packs/sprints/surface.d.ts",
            Some(
                "/** Sprints over the board. */\ndeclare const sprints: {\n  /** Starts a card: moves it to Doing. @write @throws not_found @throws wip_limit */\n  start(id: string): Promise<unknown>;\n};\n",
            ),
        ),
        (
            "packs/sprints/lib.js",
            Some(
                "export async function start(id) {\n  const card = await clax.board.move(id, \"Doing\");\n  return [card.column, (await clax.db.get(\"cards\", id)).data.column];\n}\n",
            ),
        ),
        ("packs/sprints/cases/start.json", Some(case.as_str())),
    ];
    let (s, v) = publish(&ts, None, 0, "<p>1", &edits).await;
    assert_eq!(s, 201, "{v}");
    // The board's suite and the sprints'.
    assert_eq!(suites.runs(), 2);
    assert_eq!(suites.cases.load(Ordering::SeqCst), 3);
}

/// A runner on another build whose every library test fails: what a new
/// build of Clax that breaks the board pack would answer.
struct FailsOn(&'static str);

#[async_trait::async_trait]
impl PackTests for FailsOn {
    fn build(&self) -> String {
        self.0.to_string()
    }

    async fn run(&self, pack: &ValidPack, _packs: &[ValidPack], names: &[String]) -> CaseResults {
        pack.cases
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
            .collect()
    }
}

/// On a new build, a pack of the current version with no result there
/// binds into no new run until its suite passes there: the first request that needs it
/// starts the suite once in the background, and meanwhile it is
/// undecided; once it fails there, it stays out and nothing runs again.
#[tokio::test]
async fn on_a_new_build_a_current_pack_is_decided_once_and_left_out_when_it_fails() {
    let ts = TestServer::spawn().await;
    let (s, v) = publish(&ts, None, 0, "<p>1", &[]).await;
    assert_eq!(s, 201, "{v}");
    let id = ArtifactId::parse(v["artifact"]["id"].as_str().unwrap()).unwrap();
    let pack = ts.store.version_packs(&id, 1).unwrap().remove(0);
    let suites = install(&ts, FailsOn("0.0.0+lib.1+next"));
    // Nothing kept on the new build: undecided, and one suite starts however
    // many requests ask before it ends.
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
    assert_eq!(suites.runs(), 1);
    // Decided failed there: left out of new runs, and nothing runs again.
    assert_eq!(
        ts.store.pack_bindable(&id, 1, &pack).unwrap(),
        Bindable::Failed
    );
    assert_eq!(suites.runs(), 1);
    // The result of the old build is not touched.
    assert_eq!(
        ts.store
            .pack_test_result(&pack.hash, &pack.clax_pack, &daemon_build())
            .unwrap()
            .unwrap()
            .status,
        TestStatus::Passed
    );
}

/// [`OutOfCpu`] on another build, each library test held until `gate` gives
/// a permit or is closed: a suite stays in flight while requests arrive.
struct HeldOutOfCpu {
    build: &'static str,
    gate: Arc<tokio::sync::Semaphore>,
}

#[async_trait::async_trait]
impl PackTests for HeldOutOfCpu {
    fn build(&self) -> String {
        self.build.to_string()
    }

    async fn run(&self, pack: &ValidPack, packs: &[ValidPack], names: &[String]) -> CaseResults {
        // Closed, the gate lets every case through.
        let _held = self.gate.acquire().await;
        OutOfCpu.run(pack, packs, names).await
    }
}

/// The message of a refused start, `v`'s.
fn message(v: &Value) -> &str {
    v["error"]["message"].as_str().unwrap_or_default()
}

/// On a new build, however many requests ask for a pack with no result
/// there, one suite runs, and the requests that arrive while it runs start
/// nothing; each is told to try again. Once that suite ends inconclusive,
/// requests start nothing: each is told the pack's cases must be fixed and
/// the pack published again.
#[tokio::test]
async fn a_new_build_decides_a_pack_once_and_an_inconclusive_result_is_not_run_again_by_requests() {
    let ts = TestServer::spawn().await;
    let (s, v) = publish(&ts, None, 0, "<p>1", &[]).await;
    assert_eq!(s, 201, "{v}");
    let aid = v["artifact"]["id"].as_str().unwrap().to_string();
    let id = ArtifactId::parse(&aid).unwrap();
    let pack = ts.store.version_packs(&id, 1).unwrap().remove(0);
    provider_key(&ts).await;
    let next = "0.0.0+lib.1+next";
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let suites = install(
        &ts,
        HeldOutOfCpu {
            build: next,
            gate: gate.clone(),
        },
    );
    let start = || {
        send(
            authed(
                &ts,
                Method::POST,
                &format!("/api/artifacts/{aid}/agent-runs"),
            )
            .json(&json!({"agent": "board/groomer", "request": {"ask": "Tidy"}})),
        )
    };
    // No result on the new build: concurrent requests, one suite.
    for _ in 0..4 {
        assert_eq!(
            ts.store.pack_bindable(&id, 1, &pack).unwrap(),
            Bindable::Undecided
        );
    }
    let refused = futures::future::join_all((0..4).map(|_| start())).await;
    for (s, v) in &refused {
        assert_eq!((*s, code(v)), (409, "tests_inconclusive"), "{v}");
        assert!(
            message(v).contains("they are being run now: start it again once they pass"),
            "{v}"
        );
    }
    gate.close();
    let kept = clax_testkit::until("the suite on the new build", || async {
        ts.store
            .pack_test_result(&pack.hash, &pack.clax_pack, next)
            .unwrap()
    })
    .await;
    assert_eq!(kept.status, TestStatus::Inconclusive);
    assert_eq!(suites.runs(), 1, "one suite for every request");
    // Kept inconclusive: no request runs it again.
    for _ in 0..4 {
        assert_eq!(
            ts.store.pack_bindable(&id, 1, &pack).unwrap(),
            Bindable::Inconclusive
        );
    }
    let refused = futures::future::join_all((0..4).map(|_| start())).await;
    for (s, v) in &refused {
        assert_eq!((*s, code(v)), (409, "tests_inconclusive"), "{v}");
        assert!(
            message(v).contains("fix its cases so they pass and publish the pack again"),
            "{v}"
        );
    }
    assert_eq!(suites.runs(), 1, "nothing runs again");
}

/// The daemon's sandbox under another build's name: what a new build of
/// Clax under which the board's cases still pass answers.
struct PassesOn(&'static str, SandboxTests);

#[async_trait::async_trait]
impl PackTests for PassesOn {
    fn build(&self) -> String {
        self.0.to_string()
    }

    async fn run(&self, pack: &ValidPack, packs: &[ValidPack], names: &[String]) -> CaseResults {
        self.1.run(pack, packs, names).await
    }
}

/// After an upgrade (a new build key) the current version's pack binds
/// nothing until its suite has passed on the new build: a start of its agent is refused
/// 409 `tests_inconclusive`, which starts the suite; once it passes there,
/// the same start runs.
#[tokio::test]
async fn after_a_new_build_a_pack_binds_only_once_its_suite_passes_there() {
    let ts = TestServer::spawn().await;
    let (s, v) = publish(&ts, None, 0, "<p>1", &[]).await;
    assert_eq!(s, 201, "{v}");
    let aid = v["artifact"]["id"].as_str().unwrap().to_string();
    let id = ArtifactId::parse(&aid).unwrap();
    let pack = ts.store.version_packs(&id, 1).unwrap().remove(0);
    provider_key(&ts).await;
    let next = "0.0.0+lib.1+next";
    let suites = install(&ts, PassesOn(next, SandboxTests::for_daemon()));
    let start = || {
        send(
            authed(
                &ts,
                Method::POST,
                &format!("/api/artifacts/{aid}/agent-runs"),
            )
            .json(&json!({"agent": "board/groomer", "request": {"ask": "Tidy"}})),
        )
    };
    let (s, v) = start().await;
    assert_eq!((s, code(&v)), (409, "tests_inconclusive"), "{v}");
    let kept = clax_testkit::until("the suite on the new build", || async {
        ts.store
            .pack_test_result(&pack.hash, &pack.clax_pack, next)
            .unwrap()
    })
    .await;
    assert_eq!(kept.status, TestStatus::Passed);
    assert_eq!(suites.runs(), 1);
    let (s, v) = start().await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(
        v["run"]["packs"],
        json!([{"name": "board", "hash": BOARD_HASH}])
    );
    assert_eq!(suites.runs(), 1, "nothing runs again");
}

/// Sets the instance's model key, so an agent's start goes as far as its
/// pack's tests.
async fn provider_key(ts: &TestServer) {
    let r = ts
        .client
        .put(format!("{}/api/admin/provider/key", ts.base))
        .header("cookie", ts.owner_cookie())
        .json(&json!({"key": "sk-ant-api03-AGENTTESTSKEY-abcd"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
}

/// A hash published with its undecided tests accepted ("publish anyway")
/// is published, but binds into no run: the packs read says so, and a
/// start of its agent is refused 409 `tests_inconclusive`, telling the
/// starter to fix the pack's cases and publish it again; no request runs
/// its tests again on this build.
#[tokio::test]
async fn a_hash_published_anyway_binds_nothing_and_no_request_runs_its_tests_again() {
    let ts = TestServer::spawn().await;
    install(&ts, OutOfCpu);
    let (s, v) = publish(
        &ts,
        None,
        0,
        "<p>1",
        &[("clax.json", Some(r#"{"capabilities": {"db": {}}}"#))],
    )
    .await;
    assert_eq!(s, 201, "{v}");
    let aid = v["artifact"]["id"].as_str().unwrap().to_string();
    let (s, _) = publish(&ts, Some(&aid), 1, "<p>2", &[]).await;
    assert_eq!(s, 409);
    let accept = format!("/api/artifacts/{aid}/pack-tests/{BOARD_HASH}");
    assert_eq!(send(authed(&ts, Method::PUT, &accept)).await.0, 200);
    let (s, v) = publish(&ts, Some(&aid), 1, "<p>3", &[]).await;
    assert_eq!(s, 201, "{v}");
    let read = format!("/api/artifacts/{aid}/packs");
    let (_, v) = send(authed(&ts, Method::GET, &read)).await;
    let tests = &v["packs"][0]["tests"];
    assert_eq!(
        (&tests["binds"], &tests["why"]),
        (&json!(false), &json!("tests_inconclusive")),
        "{v}"
    );
    provider_key(&ts).await;
    let start = || {
        send(
            authed(
                &ts,
                Method::POST,
                &format!("/api/artifacts/{aid}/agent-runs"),
            )
            .json(&json!({"agent": "board/groomer", "request": {"ask": "Tidy"}})),
        )
    };
    // Cases that would pass now are not run by a request: the kept
    // result stays inconclusive.
    let suites = install(&ts, SandboxTests::for_daemon());
    for _ in 0..3 {
        let (s, v) = start().await;
        assert_eq!((s, code(&v)), (409, "tests_inconclusive"), "{v}");
        assert!(
            message(&v).contains("fix its cases so they pass and publish the pack again"),
            "{v}"
        );
    }
    assert_eq!(suites.runs(), 0);
    assert_eq!(
        ts.store
            .pack_test_result(BOARD_HASH, "1.0", &daemon_build())
            .unwrap()
            .unwrap()
            .status,
        TestStatus::Inconclusive
    );
}

/// A hash whose tests failed on this build binds into no run: the packs
/// read says so, and a start of its agent is refused 400 `tests_failed`,
/// nothing run again.
#[tokio::test]
async fn a_hash_whose_tests_failed_here_does_not_bind() {
    let ts = TestServer::spawn().await;
    let (s, v) = publish(&ts, None, 0, "<p>1", &[]).await;
    assert_eq!(s, 201, "{v}");
    let aid = v["artifact"]["id"].as_str().unwrap().to_string();
    let next = "0.0.0+lib.1+next";
    let suites = install(&ts, FailsOn(next));
    ts.store
        .keep_pack_test_result(
            BOARD_HASH,
            "1.0",
            next,
            TestStatus::Failed,
            &json!({"pack": "board", "hash": BOARD_HASH}),
            8,
        )
        .unwrap();
    let ran = suites.runs();
    let (_, v) = send(authed(
        &ts,
        Method::GET,
        &format!("/api/artifacts/{aid}/packs"),
    ))
    .await;
    let tests = &v["packs"][0]["tests"];
    assert_eq!(
        (
            &tests["build"],
            &tests["status"],
            &tests["binds"],
            &tests["why"]
        ),
        (
            &json!(next),
            &json!("failed"),
            &json!(false),
            &json!("tests_failed")
        ),
        "{v}"
    );
    provider_key(&ts).await;
    let (s, v) = send(
        authed(
            &ts,
            Method::POST,
            &format!("/api/artifacts/{aid}/agent-runs"),
        )
        .json(&json!({"agent": "board/groomer", "request": {"ask": "Tidy"}})),
    )
    .await;
    assert_eq!((s, code(&v)), (400, "tests_failed"), "{v}");
    assert_eq!(suites.runs(), ran, "nothing runs again");
}

/// A pack that fails its tests on a new build is left out of new runs
/// alone: the clax still takes versions that carry it unchanged (nothing runs at
/// their publish), while new runs leave it out; a version that changes it
/// is tested, and refused.
#[tokio::test]
async fn a_pack_failed_on_a_new_build_binds_nothing_and_the_clax_still_publishes() {
    let ts = TestServer::spawn().await;
    let (s, v) = publish(&ts, None, 0, "<p>1", &[]).await;
    assert_eq!(s, 201, "{v}");
    let aid = v["artifact"]["id"].as_str().unwrap().to_string();
    let id = ArtifactId::parse(&aid).unwrap();
    let pack = ts.store.version_packs(&id, 1).unwrap().remove(0);
    let next = "0.0.0+lib.1+next";
    let suites = install(&ts, FailsOn(next));
    let report = json!({"pack": "board", "hash": pack.hash});
    ts.store
        .keep_pack_test_result(
            &pack.hash,
            &pack.clax_pack,
            next,
            TestStatus::Failed,
            &report,
            8,
        )
        .unwrap();
    assert_eq!(
        ts.store.pack_bindable(&id, 1, &pack).unwrap(),
        Bindable::Failed
    );
    // A page-only edit, the pack unchanged: published, nothing run, and the
    // pack still left out of new runs.
    let (s, v) = publish(&ts, Some(&aid), 1, "<p>2", &[]).await;
    assert_eq!(s, 201, "{v}");
    assert_eq!(suites.runs(), 0);
    let carried = ts.store.version_packs(&id, 2).unwrap().remove(0);
    assert_eq!(carried.hash, pack.hash);
    assert_eq!(
        ts.store.pack_bindable(&id, 2, &carried).unwrap(),
        Bindable::Failed
    );
    // A version that changes the pack runs its tests, which fail here.
    let (s, v) = publish(
        &ts,
        Some(&aid),
        2,
        "<p>3",
        &[("packs/board/skills/wip-limits.md", Some("Changed.\n"))],
    )
    .await;
    assert_eq!((s, code(&v)), (400, "tests_failed"), "{v}");
    assert_eq!(suites.runs(), 1);
    assert_eq!(current(&ts, &aid), 2);
}

/// The packs read says what this build knows of each pack's tests: passed
/// with its count, binding new runs, or undecided and accepted, by whom,
/// binding none.
#[tokio::test]
async fn the_packs_read_says_each_pack_s_test_result_and_acceptance() {
    let ts = TestServer::spawn().await;
    let (s, v) = publish(&ts, None, 0, "<p>1", &[]).await;
    assert_eq!(s, 201, "{v}");
    let aid = v["artifact"]["id"].as_str().unwrap().to_string();
    let read = format!("/api/artifacts/{aid}/packs");
    let (s, v) = send(authed(&ts, Method::GET, &read)).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(
        v["packs"][0]["tests"],
        json!({"build": daemon_build(), "status": "passed", "passed": 2, "total": 2,
               "accepted": null, "binds": true, "why": null})
    );
    // Undecided, and accepted.
    let ts = TestServer::spawn().await;
    install(&ts, OutOfCpu);
    let (s, v) = publish(
        &ts,
        None,
        0,
        "<p>1",
        &[("clax.json", Some(r#"{"capabilities": {"db": {}}}"#))],
    )
    .await;
    assert_eq!(s, 201, "{v}");
    let aid = v["artifact"]["id"].as_str().unwrap().to_string();
    let (s, _) = publish(&ts, Some(&aid), 1, "<p>2", &[]).await;
    assert_eq!(s, 409);
    let path = format!("/api/artifacts/{aid}/pack-tests/{BOARD_HASH}");
    assert_eq!(send(authed(&ts, Method::PUT, &path)).await.0, 200);
    let (s, v) = publish(&ts, Some(&aid), 1, "<p>3", &[]).await;
    assert_eq!(s, 201, "{v}");
    let read = format!("/api/artifacts/{aid}/packs");
    let (_, v) = send(authed(&ts, Method::GET, &read)).await;
    let tests = &v["packs"][0]["tests"];
    assert_eq!(tests["status"], "inconclusive", "{v}");
    assert_eq!(tests["accepted"]["by"], "owner", "{v}");
    assert_eq!(tests["accepted"]["via"], Value::Null, "{v}");
    assert_eq!(tests["binds"], false, "{v}");
    assert_eq!(tests["why"], "tests_inconclusive", "{v}");
}

/// Under a check that runs no tests every pack binds, and the packs read
/// says so, as a start reads it (`Store::pack_bindable`).
#[tokio::test]
async fn the_packs_read_binds_a_pack_under_a_check_that_runs_no_tests() {
    let ts = TestServer::spawn().await;
    ts.store
        .set_version_check(Arc::new(PackCheck::for_daemon()));
    let (s, v) = publish(&ts, None, 0, "<p>1", &[]).await;
    assert_eq!(s, 201, "{v}");
    let aid = v["artifact"]["id"].as_str().unwrap().to_string();
    let (_, v) = send(authed(
        &ts,
        Method::GET,
        &format!("/api/artifacts/{aid}/packs"),
    ))
    .await;
    let tests = &v["packs"][0]["tests"];
    assert_eq!(
        (&tests["binds"], &tests["why"]),
        (&json!(true), &Value::Null),
        "{v}"
    );
}

/// An agent's run asks what a thread run asks of its pack's tests on this
/// build: with no result here it is refused 409 `tests_inconclusive`, and
/// the suite is started once in the background; decided failed here, a
/// start is refused 400 `tests_failed`.
#[tokio::test]
async fn an_agent_s_start_follows_its_pack_s_tests_on_this_build() {
    let ts = TestServer::spawn().await;
    let (s, v) = publish(&ts, None, 0, "<p>1", &[]).await;
    assert_eq!(s, 201, "{v}");
    let aid = v["artifact"]["id"].as_str().unwrap().to_string();
    let id = ArtifactId::parse(&aid).unwrap();
    let pack = ts.store.version_packs(&id, 1).unwrap().remove(0);
    let r = ts
        .client
        .put(format!("{}/api/admin/provider/key", ts.base))
        .header("cookie", ts.owner_cookie())
        .json(&json!({"key": "sk-ant-api03-AGENTTESTSKEY-abcd"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let suites = install(&ts, FailsOn("0.0.0+lib.1+next"));
    let start = || {
        send(
            authed(
                &ts,
                Method::POST,
                &format!("/api/artifacts/{aid}/agent-runs"),
            )
            .json(&json!({"agent": "board/groomer", "request": {"ask": "Tidy"}})),
        )
    };
    // No result on this build: refused, and the suite is started.
    let (s, v) = start().await;
    assert_eq!((s, code(&v)), (409, "tests_inconclusive"), "{v}");
    let kept = clax_testkit::until("the suite on the new build", || async {
        ts.store
            .pack_test_result(&pack.hash, &pack.clax_pack, "0.0.0+lib.1+next")
            .unwrap()
    })
    .await;
    assert_eq!(kept.status, TestStatus::Failed);
    assert_eq!(suites.runs(), 1);
    // Decided failed here: refused, and nothing runs again.
    let (s, v) = start().await;
    assert_eq!((s, code(&v)), (400, "tests_failed"), "{v}");
    assert_eq!(suites.runs(), 1);
}
