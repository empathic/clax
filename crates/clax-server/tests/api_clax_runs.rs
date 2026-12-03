//! `GET /api/artifacts/<id>/runs` (`clax_server::routes::clax_runs`): every
//! ClaxBot run on a clax the caller may see, of every kind, newest first,
//! each with what started it. A thread's run is every reader's; a run of
//! the clax's agents (from its page or not) and an eval's trial are their
//! person's and an admin's alone.

use clax_core::audit::AuditCtx;
use clax_store::bot_runs::{Bindings, NewAgentRun, NewEvalRun, NewRun, RequestKind, StoredBinding};
use clax_store::credits::KeySource;
use clax_store::pack_evals::{NewEval, NewTrial};
use clax_testkit::TestServer;
use clax_testkit::remotes::json_of;
use serde_json::{Value, json};

/// The hash of the board pack the clax carries: a run of its agent is
/// made only at the hash its current version carries.
const HASH: &str = clax_testkit::packs::BOARD_HASH;

fn model(ts: &TestServer) -> String {
    ts.store
        .bot_setting(clax_store::bot_settings::Setting::ModelDefault)
        .unwrap()
        .as_str()
        .unwrap()
        .to_string()
}

/// The pack binding of a run of the board's groomer on `aid`, started by
/// the clax's page when `page`.
fn agent_bindings(aid: &str, page: bool) -> Bindings {
    let mut scope = json!({
        "pack": {"artifact": aid, "name": "board", "hash": HASH, "version": 1, "data": 1},
        "agent": {"name": "groomer", "sha256": "0".repeat(64), "declares": [], "limits": {}},
    });
    if page {
        scope["page"] = json!({"registration": "R1"});
    }
    Bindings::bound(vec![StoredBinding::bound(
        "board",
        Some(HASH.into()),
        None,
        None,
        scope,
        vec!["board.move".into()],
    )])
    .unwrap()
}

/// A thread run of `person`'s on `aid`; its ID.
fn thread_run(ts: &TestServer, aid: &str, person: &str) -> String {
    ts.store
        .create_run(
            &AuditCtx::DAEMON,
            NewRun {
                artifact_id: aid.into(),
                person: person.into(),
                request: RequestKind::Thread,
                thread_ids: vec![format!("T-{person}")],
                model: model(ts),
                key_source: KeySource::Instance,
                base_version: 1,
                agent_grant: None,
                web: String::new(),
            },
        )
        .unwrap()
        .id
}

/// A run of the clax's groomer acting for `person`, from its page when `page`; its ID.
fn agent_run(ts: &TestServer, aid: &str, person: &str, page: bool) -> String {
    ts.store
        .create_agent_run(
            &AuditCtx::DAEMON,
            NewAgentRun {
                artifact_id: aid.into(),
                base_version: 1,
                kind: "board.task".into(),
                request: json!({"ask": "Tidy"}),
                bindings: agent_bindings(aid, page),
                person: person.into(),
                model: model(ts),
                key_source: KeySource::Instance,
                agent_grant: None,
                parent_run: None,
                variant: None,
            },
            16,
        )
        .unwrap()
        .id
}

/// An eval of the board pack of `aid` with one trial, for the owner: its ID and its trial's run.
fn eval_run(ts: &TestServer, aid: &str) -> (String, String) {
    let id = clax_core::new_ulid();
    let run = NewEvalRun {
        kind: "board.task".into(),
        request: json!({"ask": "Tidy"}),
        bindings: Bindings::bound(vec![StoredBinding::bound(
            "board",
            Some(HASH.into()),
            None,
            None,
            json!({
                "pack": {"artifact": aid, "name": "board", "hash": HASH, "version": 1, "data": 1},
                "agent": {"name": "groomer", "sha256": "0".repeat(64), "declares": [], "limits": {}},
                "fixture": {"trial": format!("{id}/1")},
            }),
            vec!["board.move".into()],
        )])
        .unwrap(),
        person: clax_store::roles::OWNER.into(),
        model: model(ts),
        key_source: KeySource::Instance,
        started_by: format!("eval:{id}"),
    };
    let (_, runs, _) = ts
        .store
        .create_eval(
            &AuditCtx::DAEMON,
            NewEval {
                id: id.clone(),
                artifact: clax_core::ArtifactId::parse(aid).unwrap(),
                pack: "board".into(),
                hash: HASH.into(),
                version: 1,
                build: "test".into(),
                by: "owner".into(),
                person: clax_store::roles::OWNER.into(),
                trials: vec![NewTrial {
                    case: "groom".into(),
                    tier: "quick".into(),
                    trial: 1,
                    run,
                }],
            },
            16,
            16,
        )
        .unwrap();
    (id, runs[0].id.clone())
}

async fn get(ts: &TestServer, cookie: &str, path: &str) -> (u16, Value) {
    json_of(
        ts.client
            .get(format!("{}{path}", ts.base))
            .header("cookie", cookie)
            .send()
            .await
            .unwrap(),
    )
    .await
}

/// The runs a listing holds, by ID: `(origin, agent, eval)`.
fn by_id(v: &Value) -> std::collections::BTreeMap<String, (Value, Value, Value)> {
    v["runs"]
        .as_array()
        .unwrap_or_else(|| panic!("{v}"))
        .iter()
        .map(|r| {
            (
                r["id"].as_str().unwrap().to_string(),
                (r["origin"].clone(), r["agent"].clone(), r["eval"].clone()),
            )
        })
        .collect()
}

/// The owner lists every kind with what started it; a connected person
/// who reads the clax lists the thread runs and their own agent's run,
/// never another person's agent run nor the owner's eval; an agent is
/// refused, and an unknown clax is 404.
#[tokio::test]
async fn a_clax_lists_each_run_to_whoever_may_see_it_with_what_started_it() {
    let ts = TestServer::spawn_on("0.0.0.0".parse().unwrap(), |_| {}).await;
    let mut files = clax_testkit::packs::board_files(&[]);
    files["index.html"] = json!({"content": "<p>board</p>"});
    let (s, v) = json_of(
        ts.authed(ts.client.post(format!("{}/api/artifacts", ts.base)))
            .json(&json!({"title": "Board", "files": files}))
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(s, 201, "{v}");
    let aid = v["artifact"]["id"].as_str().unwrap().to_string();
    let bea = ts.connect_person("Bea", "clax:full").await;
    let cid = ts.connect_person("Cid", "clax:full").await;
    let bea_key = ts.store.viewer_of_grant(&bea.grant_id()).unwrap().public_id;
    let owner = clax_store::roles::OWNER;

    let t_owner = thread_run(&ts, &aid, owner);
    let a_bea = agent_run(&ts, &aid, &bea_key, false);
    let p_owner = agent_run(&ts, &aid, owner, true);
    let (eval, e_owner) = eval_run(&ts, &aid);

    let path = format!("/api/artifacts/{aid}/runs");
    let (s, v) = get(&ts, &ts.owner_cookie(), &path).await;
    assert_eq!(s, 200, "{v}");
    let runs = by_id(&v);
    assert_eq!(runs.len(), 4, "{v}");
    assert_eq!(runs[&t_owner], (json!("thread"), Value::Null, Value::Null));
    assert_eq!(
        runs[&a_bea],
        (json!("agent"), json!("board/groomer"), Value::Null)
    );
    assert_eq!(
        runs[&p_owner],
        (json!("page"), json!("board/groomer"), Value::Null)
    );
    assert_eq!(
        runs[&e_owner],
        (json!("eval"), json!("board/groomer"), json!(eval))
    );
    // Newest first.
    let order: Vec<&str> = v["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["started_at"].as_str().unwrap())
        .collect();
    let mut sorted = order.clone();
    sorted.sort_by(|a, b| b.cmp(a));
    assert_eq!(order, sorted, "{v}");

    // Bea reads the thread run and her own agent's run.
    let (s, v) = get(
        &ts,
        &clax_testkit::where_to_ask::browser_of(&ts, &bea),
        &path,
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let runs = by_id(&v);
    assert_eq!(
        runs.keys()
            .cloned()
            .collect::<std::collections::BTreeSet<_>>(),
        [t_owner.clone(), a_bea.clone()].into_iter().collect(),
        "{v}"
    );
    // Cid, who reads the clax too, reads the thread run alone.
    let (s, v) = get(
        &ts,
        &clax_testkit::where_to_ask::browser_of(&ts, &cid),
        &path,
    )
    .await;
    assert_eq!(s, 200, "{v}");
    let runs = by_id(&v);
    assert_eq!(runs.keys().collect::<Vec<_>>(), vec![&t_owner], "{v}");
    assert!(!v.to_string().contains(&eval), "{v}");

    // A person's agent is refused; an unknown clax is 404.
    let sid = bea.register("claude", "bea-1").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (s, v) = json_of(bea.agent("GET", &path, Some(&sid), None).await).await;
    assert_eq!(s, 403, "{v}");
    assert!(v["runs"].is_null(), "{v}");
    let (s, _) = get(&ts, &ts.owner_cookie(), "/api/artifacts/0000000000zz/runs").await;
    assert_eq!(s, 404);
}
