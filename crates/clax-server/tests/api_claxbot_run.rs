//! ClaxBot runs end to end on a daemon (spec
//! docs/superpowers/specs/2026-10-21-claxbot-design.md §4, §10): a thread
//! sent to ClaxBot runs on the daemon's driver against a scripted
//! Messages API, its steps show in `GET /api/bot/runs/<id>`, and its
//! events stream with IDs `<step>.<attempt>:<seq>`, replayed after a
//! `Last-Event-ID`.

use clax_core::audit::AuditCtx;
use clax_store::bot_settings::Setting;
use clax_testkit::TestServer;
use clax_testkit::fake_messages::{FakeMessages, Turn};
use clax_testkit::within;
use futures::StreamExt;
use serde_json::{Value, json};

const KEY: &str = "sk-ant-api03-FAKEKEYFORTESTS-wxyz";

/// The settings of a daemon driving runs against the fake at `base`. A
/// script's watchdog runs on real time, four times its CPU budget while
/// the engine is busy (`clax_bot_js::Watchdog`): the budget is set far past
/// the HANG guard, so a loaded machine never has the watchdog end a run.
fn on_fake(base: &str) -> [(Setting, Option<Value>); 2] {
    [
        (Setting::BaseUrl, Some(json!(base))),
        (Setting::ScriptCpuMs, Some(json!(600_000))),
    ]
}

/// A daemon driving runs against `fake`, its instance key set.
async fn daemon(fake: &FakeMessages) -> TestServer {
    let ts = TestServer::spawn_with(|s| {
        let d = clax_server::bot::driver(s);
        clax_server::bot::start_driver(&d);
    })
    .await;
    model(&ts, fake).await;
    ts
}

/// Points `ts`'s ClaxBot at `fake`, with the instance key set after: a new
/// address drops the key.
async fn model(ts: &TestServer, fake: &FakeMessages) {
    ts.store
        .set_bot_settings(&AuditCtx::DAEMON, &on_fake(&fake.base))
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

/// The events of run `rid` after `after`, read until `run_end`: (ID,
/// event, data).
async fn events(ts: &TestServer, rid: &str, after: Option<&str>) -> Vec<(String, String, Value)> {
    let mut req = ts
        .client
        .get(format!("{}/api/bot/runs/{rid}/events", ts.base))
        .header("cookie", ts.owner_cookie());
    if let Some(a) = after {
        req = req.header("last-event-id", a);
    }
    let res = req.send().await.unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()["content-type"], "text/event-stream");
    let mut body = res.bytes_stream();
    let (mut buf, mut out) = (String::new(), Vec::new());
    let read = async {
        while let Some(chunk) = body.next().await {
            buf.push_str(&String::from_utf8_lossy(&chunk.unwrap()));
            while let Some(end) = buf.find("\n\n") {
                let frame = buf[..end].to_string();
                buf.drain(..end + 2);
                let (mut id, mut ev, mut data) = (String::new(), String::new(), Value::Null);
                for line in frame.lines() {
                    if let Some(v) = line.strip_prefix("id: ") {
                        id = v.to_string();
                    } else if let Some(v) = line.strip_prefix("event: ") {
                        ev = v.to_string();
                    } else if let Some(v) = line.strip_prefix("data: ") {
                        data = serde_json::from_str(v).unwrap();
                    }
                }
                if ev.is_empty() {
                    continue;
                }
                let end = ev == "run_end";
                out.push((id, ev, data));
                if end {
                    return;
                }
            }
        }
    };
    within("the run's end", read).await;
    out
}

/// `(step, attempt, seq)` of an event ID.
fn id_of(id: &str) -> (i64, i64, i64) {
    let (sa, seq) = id.split_once(':').unwrap();
    let (s, a) = sa.split_once('.').unwrap();
    (s.parse().unwrap(), a.parse().unwrap(), seq.parse().unwrap())
}

#[tokio::test]
async fn a_thread_sent_to_claxbot_runs_streams_and_replays() {
    let fake = FakeMessages::start(vec![
        Turn::script(
            "tu_1",
            "Look at the page",
            "const a = await clax.artifact.get(); console.log(a.title); return a.version;",
        ),
        Turn::finish("The page is titled Notes, at version 1."),
    ])
    .await;
    let ts = daemon(&fake).await;
    let aid = ts.publish("Notes", &[("index.html", "<p>hi</p>")]).await["artifact"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let tid = ts.thread(&aid, 1, "What is this page?").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let res = ts
        .client
        .post(format!("{}/api/bot/runs", ts.base))
        .header("cookie", ts.owner_cookie())
        .json(&json!({"thread_ids": [tid], "artifact_id": aid}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 201);
    let run: Value = res.json().await.unwrap();
    let rid = run["run"]["id"].as_str().unwrap().to_string();

    let all = events(&ts, &rid, None).await;
    let names: Vec<&str> = all.iter().map(|(_, e, _)| e.as_str()).collect();
    assert_eq!(names.first(), Some(&"step_started"), "{names:?}");
    assert_eq!(names.last(), Some(&"run_end"), "{names:?}");
    assert!(
        names.contains(&"script") && names.contains(&"call"),
        "{names:?}"
    );
    // IDs never repeat and order by (step, attempt, seq).
    let ids: Vec<(i64, i64, i64)> = all.iter().map(|(i, _, _)| id_of(i)).collect();
    let mut sorted = ids.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(ids, sorted);
    // The shapes the run panel reads.
    let started = &all[0].2;
    assert_eq!(
        (&started["step"]["n"], &started["step"]["status"]),
        (&json!(1), &json!("running"))
    );
    let call = all.iter().find(|(_, e, _)| e == "call").unwrap();
    assert_eq!(call.2["call"]["op"], "artifact.get");
    assert_eq!(call.2["call"]["ok"], true);
    assert!(call.2["call"]["ms"].is_u64(), "{}", call.2);
    let done: Vec<&Value> = all
        .iter()
        .filter(|(_, e, _)| e == "step_done")
        .map(|(_, _, d)| d)
        .collect();
    let script = done.iter().find(|d| d["step"]["kind"] == "script").unwrap();
    assert_eq!(script["step"]["title"], "Look at the page");
    assert_eq!(script["step"]["value"], 1);
    assert_eq!(script["step"]["logs"], json!(["Notes"]));
    let end = &all.last().unwrap().2;
    assert_eq!(end["run"]["status"], "finished", "{end}");

    // The run as GET shows it.
    let r: Value = ts
        .client
        .get(format!("{}/api/bot/runs/{rid}", ts.base))
        .header("cookie", ts.owner_cookie())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let kinds: Vec<&str> = r["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["turn", "script", "turn", "finish"], "{r}");
    assert_eq!(r["steps"][0]["text"], "Running Look at the page.");
    assert_eq!(r["steps"][0]["model"], "claude-sonnet-5-5");
    assert_eq!(
        r["steps"][3]["summary"],
        "The page is titled Notes, at version 1."
    );
    assert!(r["credits_milli"].as_i64().unwrap() > 0, "{r}");
    assert!(r["tokens"]["input"].as_i64().unwrap() > 0, "{r}");
    assert_eq!(
        r["last_event_id"].as_str(),
        Some(all.last().unwrap().0.as_str())
    );
    assert_eq!(fake.left(), 0);
    // The model was sent the key, and only to the configured URL.
    assert_eq!(fake.requests().len(), 2);

    // A reader that reconnects after the first step's end hears the rest once.
    let first_done = all
        .iter()
        .find(|(_, e, _)| e == "step_done")
        .unwrap()
        .0
        .clone();
    let rest = events(&ts, &rid, Some(&first_done)).await;
    assert!(
        rest.iter().all(|(i, _, _)| id_of(i) > id_of(&first_done)),
        "{rest:?}"
    );
    assert_eq!(rest.last().unwrap().1, "run_end");
    let kinds_done: Vec<&str> = rest
        .iter()
        .filter(|(_, e, _)| e == "step_done")
        .map(|(_, _, d)| d["step"]["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds_done, ["script", "turn", "finish"]);

    // Its audit trail: the run, its turns, its script and its call.
    let kinds: Vec<String> = ts
        .store
        .events_after(0, 10_000)
        .unwrap()
        .into_iter()
        .map(|e| e.kind)
        .filter(|k| k.starts_with("bot."))
        .collect();
    for k in [
        "bot.run_start",
        "bot.turn",
        "bot.script",
        "bot.call",
        "bot.run_end",
    ] {
        assert!(kinds.iter().any(|x| x == k), "{k} missing from {kinds:?}");
    }

    // While a run works its threads show ClaxBot working; once it ends, not.
    assert!(ts.working.for_artifact(&aid).is_empty());
    let row = ts.store.run(&rid).unwrap().unwrap();
    clax_server::bot::show_working(&ts.state, &row, true);
    let w = ts.working.for_artifact(&aid);
    assert_eq!(w.len(), 1, "{w:?}");
    assert_eq!(w[0].agent, "claxbot");
    clax_server::bot::show_working(&ts.state, &row, false);
    assert!(ts.working.for_artifact(&aid).is_empty());
}

#[tokio::test]
async fn the_servers_host_passes_the_bot_host_conformance_suite() {
    use clax_bot::host_conformance::{HostFixture, check_host};
    use clax_store::bot_runs::{NewRun, RequestKind};
    use clax_store::credits::KeySource;
    use clax_store::flags::Flag;
    let ts = TestServer::spawn().await;
    let id_of = |v: &Value| v["id"].as_str().unwrap().to_string();
    let aid = id_of(&ts.publish("Host", &[("index.html", "<p>hi</p>")]).await["artifact"]);
    let other = id_of(&ts.publish("Other", &[("index.html", "<p>x</p>")]).await["artifact"]);
    let inside = id_of(&ts.thread(&aid, 1, "Please fix the title.").await);
    let outside = id_of(&ts.thread(&aid, 1, "Not sent to ClaxBot.").await);
    let foreign = id_of(&ts.thread(&other, 1, "Another artifact's.").await);
    let rae = ts.person("Rae").await.public_id;
    let vic = ts.person("Vic").await.public_id;
    let st = ts.store.clone();
    let (a, i, r, v) = (aid.clone(), inside.clone(), rae.clone(), vic.clone());
    let (run, brief_run, reader_run, revoked_run) = tokio::task::spawn_blocking(move || {
        let read_only = clax_core::rights::Rights::parse(&json!([
            {"type": "clax-artifacts", "actions": ["read"], "locations": ["*"]},
            {"type": "clax-comments", "actions": ["read"], "locations": ["*"]},
        ]))
        .unwrap();
        st.set_person_rights(&AuditCtx::DAEMON, &r, Some(read_only))
            .unwrap();
        for p in [&r, &v] {
            st.set_flags(&AuditCtx::DAEMON, p, &[(Flag::Claxbot, true)])
                .unwrap();
        }
        let new = |person: &str, request| {
            st.create_run(
                &clax_bot::run::bot_ctx(person),
                NewRun {
                    artifact_id: a.clone(),
                    person: person.to_string(),
                    request,
                    thread_ids: vec![i.clone()],
                    model: "claude-sonnet-5-5".into(),
                    key_source: KeySource::Instance,
                    base_version: 1,
                    agent_grant: None,
                    web: String::new(),
                },
            )
            .unwrap()
        };
        (
            new("*owner", RequestKind::Thread),
            new("*owner", RequestKind::Brief),
            new(&r, RequestKind::Thread),
            new(&v, RequestKind::Thread),
        )
    })
    .await
    .unwrap();
    let st = ts.store.clone();
    let fixture = HostFixture {
        host: std::sync::Arc::new(clax_server::bot::ServerHost::new(ts.state.clone())),
        store: ts.store.clone(),
        run,
        brief_run,
        thread_outside_run: outside,
        foreign_thread: foreign,
        reader_run: Some(reader_run),
        revoked_run,
        // Between plan and run: the person loses ClaxBot.
        revoke: Box::new(move |person| {
            st.set_flags(&AuditCtx::DAEMON, person, &[(Flag::Claxbot, false)])
                .unwrap();
        }),
    };
    let results = check_host(&fixture).await;
    assert!(results.len() >= 9, "{}", results.len());
    for (name, result) in results {
        result.unwrap_or_else(|e| panic!("{name}: {e}"));
    }
    // The replies are ClaxBot's, acting for the owner, on the run's thread.
    let t = ts.store.get_thread(&inside).unwrap().unwrap();
    let reply = t
        .comments
        .iter()
        .find(|c| c.author_kind == "agent")
        .expect("a reply");
    assert!(
        reply.author_name.starts_with("ClaxBot"),
        "{}",
        reply.author_name
    );
}

#[tokio::test]
async fn a_run_edits_publishes_and_replies_as_claxbot_for_its_person() {
    let fake = FakeMessages::start(vec![]).await;
    let ts = daemon(&fake).await;
    let id_of = |v: &Value| v["id"].as_str().unwrap().to_string();
    let aid = id_of(&ts.publish("Greeting", &[("index.html", "<p>hi</p>")]).await["artifact"]);
    let tid = id_of(&ts.thread(&aid, 1, "Say hello instead.").await);
    let code = format!(
        "await clax.files.replace('index.html', 'hi', 'hello');
         const p = await clax.draft.publish({{note: 'Says hello', addresses: ['{tid}']}});
         await clax.threads.reply('{tid}', 'Changed it to say hello.');
         return p.version;"
    );
    // The fake answers in order: the edit, then the finish.
    let fake = FakeMessages::start(vec![
        Turn::script("tu_1", "Say hello", &code),
        Turn::finish("Changed the greeting."),
    ])
    .await;
    ts.store
        .set_bot_settings(&AuditCtx::DAEMON, &on_fake(&fake.base))
        .unwrap();
    // A new base URL drops the stored key: the admin enters it again.
    let res = ts
        .client
        .put(format!("{}/api/admin/provider/key", ts.base))
        .header("cookie", ts.owner_cookie())
        .json(&json!({"key": KEY}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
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
    let rid = v["run"]["id"].as_str().unwrap().to_string();
    let all = events(&ts, &rid, None).await;
    let end = &all.last().unwrap().2;
    assert_eq!(end["run"]["status"], "finished", "{end}");
    // The artifact is at version 2, with the edit.
    let a = ts
        .store
        .get_artifact(&clax_core::ArtifactId::parse(&aid).unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(a.current_version, 2);
    let (bytes, _) = ts
        .store
        .read_file_async(
            &clax_core::ArtifactId::parse(&aid).unwrap(),
            2,
            "index.html",
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(String::from_utf8(bytes).unwrap(), "<p>hello</p>");
    // The reply is ClaxBot's, acting for the owner, once.
    let t = ts.store.get_thread(&tid).unwrap().unwrap();
    let replies: Vec<_> = t
        .comments
        .iter()
        .filter(|c| c.author_kind == "agent")
        .collect();
    assert_eq!(replies.len(), 1, "{:?}", t.comments);
    assert_eq!(replies[0].body, "Changed it to say hello.");
    assert!(replies[0].author_name.starts_with("ClaxBot"));
    // The run took the thread as an agent takes one, by its session, which
    // its reply and its version name, and its end released it.
    let sid = clax_store::bot_sessions::bot_session_id(&rid);
    assert_eq!(replies[0].via_harness.as_deref(), Some("claxbot"));
    assert_eq!(
        replies[0].agent.as_ref().map(|a| a.name.as_str()),
        Some("ClaxBot")
    );
    let v2 = ts
        .store
        .get_version(&clax_core::ArtifactId::parse(&aid).unwrap(), 2)
        .unwrap()
        .unwrap();
    assert_eq!(v2.agent_name.as_deref(), Some("ClaxBot"));
    assert_eq!(v2.session_id.as_deref(), Some(sid.as_str()));
    assert!(t.sent_to_agent);
    assert_eq!(ts.store.thread_owner(&tid).unwrap(), None, "released");
    assert!(
        ts.store
            .get_session(&sid)
            .unwrap()
            .unwrap()
            .ended_at
            .is_some()
    );
    let kinds: Vec<String> = ts
        .store
        .events_after(0, 10_000)
        .unwrap()
        .into_iter()
        .filter(|e| e.body.contains(sid.as_str()))
        .map(|e| e.kind)
        .collect();
    assert!(kinds.iter().any(|k| k == "thread.take"), "{kinds:?}");
    assert!(kinds.iter().any(|k| k == "thread.release"), "{kinds:?}");
    // Recorded as ClaxBot acting for the owner.
    let publish = ts
        .store
        .events_after(0, 10_000)
        .unwrap()
        .into_iter()
        .find(|e| e.kind == "version.publish" && e.actor.contains("\"bot\""))
        .expect("the publish is recorded");
    assert!(publish.actor.contains("\"bot\""), "{}", publish.actor);
    assert!(ts.working.for_artifact(&aid).is_empty());
}

/// A LAN daemon whose driver starts only when the test says so, against
/// `fake`, its instance key set; and that driver.
async fn held_daemon(fake: &FakeMessages) -> (TestServer, std::sync::Arc<clax_bot::Driver>) {
    let held = std::sync::Arc::new(std::sync::Mutex::new(None));
    let h = held.clone();
    // On the LAN, so people connect by invite.
    let ts = TestServer::spawn_on("0.0.0.0".parse().unwrap(), move |s| {
        *h.lock().unwrap() = Some(clax_server::bot::driver(s));
    })
    .await;
    ts.store
        .set_bot_settings(&AuditCtx::DAEMON, &on_fake(&fake.base))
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
    let d = held.lock().unwrap().take().unwrap();
    (ts, d)
}

#[tokio::test]
async fn an_agents_run_never_exceeds_the_agents_grant() {
    use clax_bot::BotHost;
    use clax_store::flags::Flag;
    let fake = FakeMessages::start(vec![]).await;
    let (ts, _driver) = held_daemon(&fake).await;
    let id_of = |v: &Value| v["id"].as_str().unwrap().to_string();
    let aid = id_of(&ts.publish("Shared", &[("index.html", "<p>hi</p>")]).await["artifact"]);
    let tid = id_of(&ts.thread(&aid, 1, "Fix the title.").await);
    // Pat's agent of another machine may read and comment and send, and
    // nothing more, whatever Pat may.
    let c = ts.connect_person("Pat", "clax:full").await;
    let grant = c.grant_id();
    let pat = ts.store.viewer_of_grant(&grant).unwrap().public_id;
    let st = ts.store.clone();
    let (g, p) = (grant.clone(), pat.clone());
    tokio::task::spawn_blocking(move || {
        st.set_flags(&AuditCtx::DAEMON, &p, &[(Flag::Claxbot, true)])
            .unwrap();
        let narrow = clax_core::rights::Rights::parse(&json!([
            {"type": "clax-artifacts", "actions": ["read"], "locations": ["*"]},
            {"type": "clax-comments", "actions": ["read", "write", "reply", "send"], "locations": ["*"]},
        ]))
        .unwrap();
        st.narrow_grant(&AuditCtx::DAEMON, &g, Some(narrow)).unwrap();
    })
    .await
    .unwrap();
    let sid = id_of(&c.register("claude", "pat-1").await);
    let res = c
        .agent(
            "POST",
            &format!("/api/artifacts/{aid}/threads/{tid}/send"),
            Some(&sid),
            Some(json!({"to": "claxbot"})),
        )
        .await;
    let (s, v) = clax_testkit::remotes::json_of(res).await;
    assert_eq!(s, 200, "{v}");
    let run = ts
        .store
        .run(v["run"]["id"].as_str().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(run.person, pat);
    assert_eq!(run.agent_grant.as_deref(), Some(grant.as_str()));
    // Its writes are bounded by the grant: no publish, no document write,
    // no resolve; a reply it may make.
    let host = clax_server::bot::ServerHost::new(ts.state.clone());
    let audit = clax_bot::run::bot_ctx(&pat);
    let cx = clax_bot::OpCtx::new(&run, &audit, 900_000, 1, 0);
    let draft = clax_bot::host::PublishDraft {
        files: vec![clax_bot::host::PublishFile {
            path: "index.html".into(),
            content: b"<p>owned</p>".to_vec(),
            content_type: "text/html".into(),
        }],
        if_version: 1,
        note: None,
        addresses: vec![],
    };
    let code = |r: Result<clax_bot::host::WritePlan<'_>, clax_bot_sandbox::HostError>| match r {
        Ok(_) => "planned".to_string(),
        Err(e) => e.code,
    };
    assert_eq!(code(host.plan_publish(&cx, draft).await), "forbidden");
    assert_eq!(
        code(
            host.plan_write(
                &cx,
                "db.set",
                &[json!("notes"), json!("a"), json!({"x": 1}), json!({})]
            )
            .await
        ),
        "forbidden"
    );
    assert_eq!(
        code(host.plan_write(&cx, "threads.resolve", &[json!(tid)]).await),
        "forbidden"
    );
    assert_eq!(code(host.plan_reply(&cx, &tid, "On it.").await), "planned");
}

/// What `find` sees once it sees something: checked now and again at
/// each event the daemon publishes (a run starting or ending shows on its
/// threads as working), bounded by [`clax_testkit::HANG`]. `rx` is
/// subscribed before the action `find` waits on.
async fn when<T>(
    rx: &mut tokio::sync::broadcast::Receiver<clax_core::events::Stamped>,
    mut find: impl FnMut() -> Option<T>,
) -> T {
    use tokio::sync::broadcast::error::RecvError;
    within("the condition", async {
        loop {
            if let Some(v) = find() {
                return v;
            }
            match rx.recv().await {
                Ok(_) | Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => panic!("the daemon's events ended"),
            }
        }
    })
    .await
}

#[tokio::test]
async fn comments_on_a_claxbot_thread_follow_up_on_their_authors_credits_and_rights() {
    use clax_bot::BotHost;
    use clax_store::flags::Flag;
    let fake = FakeMessages::start(vec![
        Turn::finish("First answer."),
        Turn::finish("Answer to the owner's comment."),
        Turn::finish("Answer to Sam."),
        Turn::finish("Answer to Sam again."),
    ])
    .await;
    let (ts, driver) = held_daemon(&fake).await;
    let mut bus = ts.state.events.subscribe();
    let id_of = |v: &Value| v["id"].as_str().unwrap().to_string();
    let aid = id_of(&ts.publish("Thread", &[("index.html", "<p>hi</p>")]).await["artifact"]);
    let owner = ts.owner_cookie();
    let res = ts
        .client
        .post(format!("{}/api/artifacts/{aid}/threads", ts.base))
        .header("cookie", &owner)
        .multipart(
            reqwest::multipart::Form::new()
                .text("anchor", clax_testkit::element_anchor().to_string())
                .text("body", "Make it blue.")
                .text("version", "1"),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 201);
    let tid = id_of(&res.json::<Value>().await.unwrap()["thread"]);
    let comment = |cookie: String, body: &'static str| {
        let (client, url) = (
            ts.client.clone(),
            format!("{}/api/artifacts/{aid}/threads/{tid}/comments", ts.base),
        );
        async move {
            let res = client
                .post(url)
                .header("cookie", cookie)
                .json(&json!({"body": body}))
                .send()
                .await
                .unwrap();
            let (s, v) = clax_testkit::remotes::json_of(res).await;
            assert_eq!(s, 201, "{v}");
            v
        }
    };
    let sam = ts.person("Sam").await;
    let st = ts.store.clone();
    let p = sam.public_id.clone();
    tokio::task::spawn_blocking(move || {
        st.set_flags(&AuditCtx::DAEMON, &p, &[(Flag::Claxbot, true)])
            .unwrap()
    })
    .await
    .unwrap();
    let sam_cookie = format!("clax_viewer={}", sam.cookie);
    let lou = ts.viewer(Some("Lou")).await;
    // The send makes a run.
    let res = ts
        .client
        .post(format!("{}/api/bot/runs", ts.base))
        .header("cookie", &owner)
        .json(&json!({"thread_ids": [tid], "artifact_id": aid}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 201);
    let first = res.json::<Value>().await.unwrap()["run"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    // A second send of the thread while it works: 409 run_active, no run.
    let res = ts
        .client
        .post(format!("{}/api/bot/runs", ts.base))
        .header("cookie", &owner)
        .json(&json!({"thread_ids": [tid], "artifact_id": aid}))
        .send()
        .await
        .unwrap();
    let (s, v) = clax_testkit::remotes::json_of(res).await;
    assert_eq!(
        (s, v["error"]["code"].as_str()),
        (409, Some("run_active")),
        "{v}"
    );
    assert_eq!(v["error"]["run"]["id"], first);
    // While it works: the owner, Sam, a LAN guest and the owner again.
    // The two people are queued once each, in arrival order; the guest,
    // who may not send, is not.
    let queued = json!({"id": first, "queued": true});
    assert_eq!(
        comment(owner.clone(), "And bold, please.").await["run"],
        queued
    );
    assert_eq!(
        comment(sam_cookie.clone(), "Sam here: also italic.").await["run"],
        queued
    );
    let v = comment(format!("clax_viewer={}", lou.cookie), "Lou: nice.").await;
    assert!(v.get("run").is_none(), "{v}");
    assert_eq!(comment(owner.clone(), "Bolder still.").await["run"], queued);
    assert_eq!(
        ts.store.follow_ups(&tid).unwrap(),
        vec!["*owner".to_string(), sam.public_id.clone()]
    );
    assert_eq!(ts.store.runs_for_thread(&tid, 10).unwrap().len(), 1);
    // Each run's end starts the next queued person's run, acting for them
    // alone, on their own credits.
    clax_server::bot::start_driver(&driver);
    let all = events(&ts, &first, None).await;
    assert_eq!(all.last().unwrap().2["run"]["status"], "finished");
    // The thread's `n`th run, once it has one: the driver may have made
    // the next before this looks (runs_for_thread is newest first).
    let runs_after = |n: usize| {
        let st = ts.store.clone();
        let tid = tid.clone();
        move || {
            let mut runs = st.runs_for_thread(&tid, 10).unwrap();
            (runs.len() >= n).then(|| runs.remove(runs.len() - n))
        }
    };
    let second = when(&mut bus, runs_after(2)).await;
    assert_eq!(second.person, "*owner");
    let all = events(&ts, &second.id, None).await;
    assert_eq!(all.last().unwrap().2["run"]["status"], "finished");
    let third = when(&mut bus, runs_after(3)).await;
    assert_eq!(third.person, sam.public_id);
    let all = events(&ts, &third.id, None).await;
    assert_eq!(all.last().unwrap().2["run"]["status"], "finished");
    assert!(ts.store.follow_ups(&tid).unwrap().is_empty());
    // Only the person a run acts for speaks in it.
    let host = clax_server::bot::ServerHost::new(ts.state.clone());
    let words = |run: &clax_store::bot_runs::Run| {
        let (host, run) = (&host, run.clone());
        async move {
            let ctx = host.context(&run).await.unwrap();
            ctx.threads[0]
                .comments
                .iter()
                .filter(|c| c.from_sender)
                .map(|c| c.text.clone())
                .collect::<Vec<_>>()
        }
    };
    assert_eq!(
        words(&second).await,
        ["Make it blue.", "And bold, please.", "Bolder still."]
    );
    assert_eq!(words(&third).await, ["Sam here: also italic."]);
    // Each charged its own person.
    let spent = |p: &str| ts.store.week_usage_now(p).unwrap().spent_milli;
    assert!(spent(&sam.public_id) > 0);
    assert!(spent("*owner") > spent(&sam.public_id));
    // Sam comments once no run works on the thread: a run at once.
    let v = comment(sam_cookie, "One more, Sam.").await;
    let fourth = v["run"]["id"].as_str().expect("a follow-up run");
    assert_eq!(ts.store.run(fourth).unwrap().unwrap().person, sam.public_id);
    let all = events(&ts, fourth, None).await;
    assert_eq!(all.last().unwrap().2["run"]["status"], "finished");
}

/// A run another person starts publishes and replies as ClaxBot for them:
/// the version, its publisher card and the reply name that person, never
/// the owner (docs/contract.md "Attribution").
#[tokio::test]
async fn a_persons_run_is_attributed_to_them_never_to_the_owner() {
    use clax_store::flags::Flag;
    let fake = FakeMessages::start(vec![]).await;
    let (ts, driver) = held_daemon(&fake).await;
    let id_of = |v: &Value| v["id"].as_str().unwrap().to_string();
    let aid = id_of(&ts.publish("Greeting", &[("index.html", "<p>hi</p>")]).await["artifact"]);
    let tid = id_of(&ts.thread(&aid, 1, "Say hello instead.").await);
    let sam = ts.person("Sam").await;
    let (st, p) = (ts.store.clone(), sam.public_id.clone());
    tokio::task::spawn_blocking(move || {
        let edits = clax_core::rights::Rights::parse(&json!([
            {"type": "clax-artifacts", "actions": ["read", "update"], "locations": ["*"]},
            {"type": "clax-comments", "actions": ["read", "write", "reply", "send"], "locations": ["*"]},
        ]))
        .unwrap();
        st.set_person_rights(&AuditCtx::DAEMON, &p, Some(edits))
            .unwrap();
        st.set_flags(&AuditCtx::DAEMON, &p, &[(Flag::Claxbot, true)])
            .unwrap();
    })
    .await
    .unwrap();
    let code = format!(
        "await clax.files.replace('index.html', 'hi', 'hello');
         const p = await clax.draft.publish({{note: 'Says hello', addresses: ['{tid}']}});
         await clax.threads.reply('{tid}', 'Changed it to say hello.');
         return p.version;"
    );
    let fake = FakeMessages::start(vec![
        Turn::script("tu_1", "Say hello", &code),
        Turn::finish("Changed the greeting."),
    ])
    .await;
    ts.store
        .set_bot_settings(&AuditCtx::DAEMON, &on_fake(&fake.base))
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
    // Sam sends the thread to ClaxBot: the run acts for Sam.
    let res = ts
        .client
        .post(format!("{}/api/bot/runs", ts.base))
        .header("cookie", format!("clax_viewer={}", sam.cookie))
        .json(&json!({"thread_ids": [tid], "artifact_id": aid}))
        .send()
        .await
        .unwrap();
    let (status, v) = clax_testkit::remotes::json_of(res).await;
    assert_eq!(status, 201, "{v}");
    let rid = v["run"]["id"].as_str().unwrap().to_string();
    assert_eq!(ts.store.run(&rid).unwrap().unwrap().person, sam.public_id);
    clax_server::bot::start_driver(&driver);
    let all = events(&ts, &rid, None).await;
    assert_eq!(
        all.last().unwrap().2["run"]["status"],
        "finished",
        "{all:?}"
    );
    // The version ClaxBot published is Sam's.
    let id = clax_core::ArtifactId::parse(&aid).unwrap();
    let v2 = ts.store.get_version(&id, 2).unwrap().unwrap();
    assert_eq!(v2.authors.person.as_deref(), Some(sam.public_id.as_str()));
    // Its publisher card names Sam; the artifact's maker is the owner.
    let res = ts
        .client
        .get(format!("{}/api/artifacts/{aid}/head", ts.base))
        .header("cookie", ts.owner_cookie())
        .send()
        .await
        .unwrap();
    let (status, head) = clax_testkit::remotes::json_of(res).await;
    assert_eq!(status, 200, "{head}");
    assert_eq!(head["version"], 2, "{head}");
    assert_eq!(head["published_by"]["name"], "Sam", "{head}");
    assert_eq!(head["published_by"]["public_id"], sam.public_id.as_str());
    assert_eq!(head["published_by"]["known"], true);
    assert_eq!(head["owner"]["known"], true);
    assert_ne!(head["owner"]["public_id"], sam.public_id.as_str());
    // The reply is ClaxBot's for Sam, and recorded as Sam's agent's.
    let t = ts.store.get_thread(&tid).unwrap().unwrap();
    let reply = t
        .comments
        .iter()
        .find(|c| c.author_kind == "agent")
        .expect("ClaxBot replied");
    assert_eq!(reply.author_name, "ClaxBot (for Sam)");
    assert_eq!(reply.agent_person.as_deref(), Some(sam.public_id.as_str()));
    // A version and an artifact from before authors were required (no
    // person recorded) read as unknown, never as the owner.
    let db = rusqlite::Connection::open(ts.home.db_path()).unwrap();
    db.execute(
        "UPDATE versions SET person = NULL WHERE artifact_id = ?1 AND n = 2",
        [&aid],
    )
    .unwrap();
    db.execute("UPDATE artifacts SET person = NULL WHERE id = ?1", [&aid])
        .unwrap();
    drop(db);
    let res = ts
        .client
        .get(format!("{}/api/artifacts/{aid}/head", ts.base))
        .header("cookie", ts.owner_cookie())
        .send()
        .await
        .unwrap();
    let (status, head) = clax_testkit::remotes::json_of(res).await;
    assert_eq!(status, 200, "{head}");
    let unknown = json!({"name": "Unknown", "login": null, "public_id": null, "known": false});
    assert_eq!(head["published_by"], unknown, "{head}");
    assert_eq!(head["owner"], unknown, "{head}");
}

#[tokio::test]
async fn a_reader_of_the_artifact_sees_a_runs_outline_alone_and_loses_it_with_their_rights() {
    use clax_bot::{Event, EventSink};
    let fake = FakeMessages::start(vec![Turn::script(
        "tu_1",
        "Look",
        "const a = await clax.artifact.get(); console.log('secret ' + a.title); return a.title;",
    ), Turn::finish("Done.")])
    .await;
    let ts = daemon(&fake).await;
    let id_of = |v: &Value| v["id"].as_str().unwrap().to_string();
    let aid = id_of(
        &ts.publish("Private notes", &[("index.html", "<p>hi</p>")])
            .await["artifact"],
    );
    let tid = id_of(&ts.thread(&aid, 1, "Read it.").await);
    let res = ts
        .client
        .post(format!("{}/api/bot/runs", ts.base))
        .header("cookie", ts.owner_cookie())
        .json(&json!({"thread_ids": [tid], "artifact_id": aid}))
        .send()
        .await
        .unwrap();
    let rid = res.json::<Value>().await.unwrap()["run"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let _ = events(&ts, &rid, None).await;
    // A connected person who may read the artifact: the outline only.
    let rae = ts.person("Rae").await;
    let r: Value = ts
        .client
        .get(format!("{}/api/bot/runs/{rid}", ts.base))
        .header("cookie", format!("clax_viewer={}", rae.cookie))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let text = r.to_string();
    assert!(
        !text.contains("secret") && !text.contains("clax.artifact.get"),
        "{r}"
    );
    assert!(r["steps"][0].get("text").is_none(), "{r}");
    assert_eq!(r["steps"][1]["title"], "Look");
    assert_eq!(r["steps"][1]["calls"][0]["op"], "artifact.get");
    // The owner sees it all.
    let o: Value = ts
        .client
        .get(format!("{}/api/bot/runs/{rid}", ts.base))
        .header("cookie", ts.owner_cookie())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(o["steps"][1]["logs"], json!(["secret Private notes"]));
    // Over the events too.
    let res = ts
        .client
        .get(format!("{}/api/bot/runs/{rid}/events", ts.base))
        .header("cookie", format!("clax_viewer={}", rae.cookie))
        .send()
        .await
        .unwrap();
    let body = within("the run's events", res.text()).await.unwrap();
    assert!(
        !body.contains("secret") && !body.contains("clax.artifact.get"),
        "{body}"
    );
    assert!(body.contains("event: run_end"), "{body}");
    // A live stream ends at the next step's end once its reader may no
    // longer read the artifact.
    let st = ts.store.clone();
    let run = st
        .create_run(
            &clax_bot::run::bot_ctx("*owner"),
            clax_store::bot_runs::NewRun {
                artifact_id: aid.clone(),
                person: "*owner".into(),
                request: clax_store::bot_runs::RequestKind::Thread,
                thread_ids: vec![],
                model: "claude-sonnet-5-5".into(),
                key_source: clax_store::credits::KeySource::Instance,
                base_version: 1,
                agent_grant: None,
                web: String::new(),
            },
        )
        .unwrap();
    let res = ts
        .client
        .get(format!("{}/api/bot/runs/{}/events", ts.base, run.id))
        .header("cookie", format!("clax_viewer={}", rae.cookie))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let mut body = res.bytes_stream();
    let hub = ts.state.bot.events.clone();
    hub.emit(
        &run.id,
        1,
        1,
        Event::StepStarted {
            kind: clax_store::bot_runs::StepKind::Turn,
        },
    );
    let first = within("the first event", body.next())
        .await
        .unwrap()
        .unwrap();
    assert!(String::from_utf8_lossy(&first).contains("step_started"));
    let p = rae.public_id.clone();
    let st = ts.store.clone();
    tokio::task::spawn_blocking(move || {
        st.set_person_rights(
            &AuditCtx::DAEMON,
            &p,
            Some(clax_core::rights::Rights::parse(&json!([])).unwrap()),
        )
        .unwrap()
    })
    .await
    .unwrap();
    hub.emit(
        &run.id,
        1,
        1,
        Event::StepDone {
            kind: clax_store::bot_runs::StepKind::Turn,
            credits_milli: Some(0),
            run_credits_milli: 0,
            summary: json!({}),
        },
    );
    let rest = within("the stream's end", async {
        let mut out = Vec::new();
        while let Some(chunk) = body.next().await {
            out.extend_from_slice(&chunk.unwrap());
        }
        out
    })
    .await;
    assert!(!String::from_utf8_lossy(&rest).contains("step_done"));
}

#[tokio::test]
async fn a_run_stopped_by_a_model_error_shows_the_providers_answer_to_its_person_and_admins_alone()
{
    // No turn scripted: the first request is answered 400
    // `invalid_request_error`, "no scripted turn left".
    let fake = FakeMessages::start(vec![]).await;
    let ts = daemon(&fake).await;
    let id_of = |v: &Value| v["id"].as_str().unwrap().to_string();
    let aid = id_of(&ts.publish("Notes", &[("index.html", "<p>hi</p>")]).await["artifact"]);
    let tid = id_of(&ts.thread(&aid, 1, "Make it blue").await);
    let res = ts
        .client
        .post(format!("{}/api/bot/runs", ts.base))
        .header("cookie", ts.owner_cookie())
        .json(&json!({"thread_ids": [tid], "artifact_id": aid}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 201);
    let rid = res.json::<Value>().await.unwrap()["run"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let evs = events(&ts, &rid, None).await;
    let stopped = |steps: &Value| -> Value {
        steps
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["kind"] == "stopped")
            .cloned()
            .unwrap_or_else(|| panic!("a stopped step: {steps}"))
    };
    let detail = |step: &Value| {
        let d = &step["error_detail"];
        assert_eq!(
            (&d["class"], &d["status"], &d["type"], &d["message"]),
            (
                &json!("invalid_request"),
                &json!(400),
                &json!("invalid_request_error"),
                &json!("no scripted turn left")
            ),
            "{step}"
        );
    };
    // The run's person: in the run and in its events' `step_done`.
    let read = |cookie: String| {
        let ts = &ts;
        let rid = rid.clone();
        async move {
            let res = ts
                .client
                .get(format!("{}/api/bot/runs/{rid}", ts.base))
                .header("cookie", cookie)
                .send()
                .await
                .unwrap();
            assert_eq!(res.status(), 200);
            res.json::<Value>().await.unwrap()
        }
    };
    let own = read(ts.owner_cookie()).await;
    assert_eq!(own["status"], "stopped", "{own}");
    let step = stopped(&own["steps"]);
    assert_eq!(step["reason"], "model_error", "{own}");
    detail(&step);
    let done = evs
        .iter()
        .find(|(_, ev, d)| ev == "step_done" && d["step"]["kind"] == "stopped")
        .unwrap_or_else(|| panic!("the stopped step's step_done: {evs:?}"));
    detail(&done.2["step"]);

    // An admin.
    let ana = ts.person("Ana").await;
    ts.store
        .set_admin(&AuditCtx::DAEMON, &ana.public_id, true)
        .unwrap();
    detail(&stopped(
        &read(format!("clax_viewer={}", ana.cookie)).await["steps"],
    ));

    // A reader of the artifact: the stop's reason, never the provider's words.
    let rae = ts.person("Rae").await;
    let r = read(format!("clax_viewer={}", rae.cookie)).await;
    let step = stopped(&r["steps"]);
    assert_eq!(step["reason"], "model_error", "{r}");
    assert!(step.get("error_detail").is_none(), "{r}");
    assert!(!r.to_string().contains("no scripted turn left"), "{r}");
    let res = ts
        .client
        .get(format!("{}/api/bot/runs/{rid}/events", ts.base))
        .header("cookie", format!("clax_viewer={}", rae.cookie))
        .send()
        .await
        .unwrap();
    let body = clax_testkit::within("the response body", res.text())
        .await
        .unwrap();
    assert!(body.contains("event: run_end"), "{body}");
    assert!(
        !body.contains("error_detail") && !body.contains("no scripted turn left"),
        "{body}"
    );

    // The failure is the instance key's last problem.
    let p: Value = ts
        .client
        .get(format!("{}/api/admin/provider", ts.base))
        .header("cookie", ts.owner_cookie())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(p["key"]["last_problem"]["class"], "invalid_request", "{p}");
    assert_eq!(
        p["key"]["problem"],
        "the instance key: the last request with it failed: the provider refused the request",
        "{p}"
    );
}

/// What the provider says of the instance key's refusal: planted, to be
/// found nowhere a person who is not an admin reads.
const PLANTED: &str = "PLANTED-zq7 organization key revoked";
const PLANTED_ID: &str = "req_PLANTEDzq7";
/// What the provider says of a person's own key's refusal.
const OWN_SAID: &str = "OWNKEY-m3 credit balance too low";

/// `GET path` as `cookie`: its status and its body as text.
async fn get_text(ts: &TestServer, cookie: &str, path: &str) -> (u16, String) {
    let res = ts
        .client
        .get(format!("{}{path}", ts.base))
        .header("cookie", cookie)
        .send()
        .await
        .unwrap();
    let status = res.status().as_u16();
    let body = clax_testkit::within("the response body", res.text())
        .await
        .unwrap();
    (status, body)
}

/// Starts a run of `tid` on `aid` as `cookie` and waits for its end: its ID.
async fn run_to_end(ts: &TestServer, cookie: &str, aid: &str, tid: &str) -> String {
    let res = ts
        .client
        .post(format!("{}/api/bot/runs", ts.base))
        .header("cookie", cookie)
        .json(&json!({"thread_ids": [tid], "artifact_id": aid}))
        .send()
        .await
        .unwrap();
    let (s, v) = clax_testkit::remotes::json_of(res).await;
    assert_eq!(s, 201, "{v}");
    let rid = v["run"]["id"].as_str().unwrap().to_string();
    events(ts, &rid, None).await;
    rid
}

#[tokio::test]
async fn an_instance_keys_failure_is_the_admins_to_read_and_an_own_keys_its_persons() {
    use clax_store::flags::Flag;
    let fake = FakeMessages::start(vec![
        Turn::refused(401, "authentication_error", PLANTED, PLANTED_ID),
        Turn::refused(400, "invalid_request_error", OWN_SAID, "req_own1"),
    ])
    .await;
    let ts = daemon(&fake).await;
    let id_of = |v: &Value| v["id"].as_str().unwrap().to_string();
    let aid = id_of(&ts.publish("Notes", &[("index.html", "<p>hi</p>")]).await["artifact"]);
    let t1 = id_of(&ts.thread(&aid, 1, "Make it blue").await);
    let t2 = id_of(&ts.thread(&aid, 1, "Make it red").await);
    let sam = ts.person("Sam").await;
    let st = ts.store.clone();
    let p = sam.public_id.clone();
    tokio::task::spawn_blocking(move || {
        let rights = clax_core::rights::Rights::parse(&json!([
            {"type": "clax-artifacts", "actions": ["read", "update"], "locations": ["*"]},
            {"type": "clax-comments", "actions": ["read", "reply", "send"], "locations": ["*"]},
        ]))
        .unwrap();
        st.set_person_rights(&AuditCtx::DAEMON, &p, Some(rights))
            .unwrap();
        st.set_flags(&AuditCtx::DAEMON, &p, &[(Flag::Claxbot, true)])
            .unwrap();
    })
    .await
    .unwrap();
    let sam_cookie = format!("clax_viewer={}", sam.cookie);
    let owner = ts.owner_cookie();

    // Sam's run on the instance's key, refused with the key rejected.
    let rid = run_to_end(&ts, &sam_cookie, &aid, &t1).await;
    // Nothing of what the provider said reaches Sam, by any route.
    let (_, events_body) = get_text(&ts, &sam_cookie, &format!("/api/bot/runs/{rid}/events")).await;
    assert!(events_body.contains("event: run_end"), "{events_body}");
    let seen = [
        get_text(&ts, &sam_cookie, &format!("/api/bot/runs/{rid}")).await,
        get_text(&ts, &sam_cookie, &format!("/api/bot/runs?artifact={aid}")).await,
        (200, events_body),
        get_text(
            &ts,
            &sam_cookie,
            &format!("/api/artifacts/{aid}/threads/{t1}"),
        )
        .await,
        get_text(&ts, &sam_cookie, "/api/audit").await,
        get_text(&ts, &sam_cookie, "/api/me/bot").await,
    ];
    for (status, body) in &seen {
        assert_eq!(*status, 200, "{body}");
        for hidden in [
            PLANTED,
            "PLANTED",
            PLANTED_ID,
            "authentication_error",
            "key_rejected",
            "error_detail",
            "refused the key",
            KEY,
        ] {
            assert!(!body.contains(hidden), "{hidden} in {body}");
        }
    }
    let (_, run) = &seen[0];
    let run: Value = serde_json::from_str(run).unwrap();
    assert_eq!(run["reason"], "model_error", "{run}");
    let stop = run["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["kind"] == "stopped")
        .unwrap();
    assert_eq!(stop["reason"], "model_error", "{stop}");
    assert_eq!(stop["instance_problem"], json!({"busy": false}), "{stop}");
    assert!(
        seen[3]
            .1
            .contains("I could not use this Clax's model provider"),
        "{}",
        seen[3].1
    );
    // Nor is the log theirs.
    let (status, body) = get_text(&ts, &sam_cookie, "/api/admin/provider/failures").await;
    assert_eq!(status, 403, "{body}");
    assert!(!body.contains(PLANTED), "{body}");

    // An admin (the owner) sees it in the run, and in the log.
    let (_, body) = get_text(&ts, &owner, &format!("/api/bot/runs/{rid}")).await;
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["reason"], "key_rejected", "{v}");
    let stop = v["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["kind"] == "stopped")
        .unwrap();
    assert_eq!(stop["error_detail"]["message"], PLANTED, "{stop}");
    assert!(stop.get("instance_problem").is_none(), "{stop}");
    for q in [
        String::new(),
        format!("?person={}", sam.public_id),
        format!("?run={rid}"),
        "?class=auth&status=401&model=claude-sonnet-5-5".to_string(),
        "?since=2000-01-01T00:00:00Z".to_string(),
    ] {
        let (status, body) =
            get_text(&ts, &owner, &format!("/api/admin/provider/failures{q}")).await;
        assert_eq!(status, 200, "{body}");
        assert!(!body.contains(KEY), "{body}");
        let v: Value = serde_json::from_str(&body).unwrap();
        let f = &v["failures"][0];
        assert_eq!(v["failures"].as_array().unwrap().len(), 1, "{q}: {v}");
        assert_eq!(f["run_id"], rid.as_str(), "{f}");
        assert_eq!(f["person"]["id"], sam.public_id.as_str(), "{f}");
        assert_eq!(f["person"]["name"], "Sam", "{f}");
        assert_eq!(
            (
                &f["class"],
                &f["status"],
                &f["type"],
                &f["message"],
                &f["request_id"]
            ),
            (
                &json!("auth"),
                &json!(401),
                &json!("authentication_error"),
                &json!(PLANTED),
                &json!(PLANTED_ID)
            ),
            "{f}"
        );
        assert_eq!(f["request"], "clax.thread", "{f}");
        assert_eq!(f["key_source"], "instance", "{f}");
        assert_eq!(f["since_key_change"], true, "{f}");
        assert!(
            f["host"].as_str().is_some_and(|h| h.contains("127.0.0.1")),
            "{f}"
        );
        assert_eq!(v["next"], Value::Null);
    }
    let (_, body) = get_text(&ts, &owner, "/api/admin/provider/failures?person=nobody").await;
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap()["failures"],
        json!([])
    );
    let (status, _) = get_text(&ts, &owner, "/api/admin/provider/failures?since=yesterday").await;
    assert_eq!(status, 400);
    // The view is recorded.
    let viewed = ts
        .store
        .events_after(0, 10_000)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == "view.admin" && e.body.contains("\"provider.failures\""))
        .count();
    assert!(
        viewed >= 1,
        "view.admin {{page: provider.failures}} is recorded"
    );

    // Sam's own key: the refusal is theirs to read, and not logged.
    let res = ts
        .client
        .put(format!("{}/api/me/bot/key", ts.base))
        .header("cookie", &sam_cookie)
        .json(&json!({"key": "sk-ant-api03-SAMSOWNKEY-1234"}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let own = run_to_end(&ts, &sam_cookie, &aid, &t2).await;
    let (_, body) = get_text(&ts, &sam_cookie, &format!("/api/bot/runs/{own}")).await;
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["key_source"], "own", "{v}");
    let stop = v["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["kind"] == "stopped")
        .unwrap();
    assert_eq!(stop["error_detail"]["message"], OWN_SAID, "{stop}");
    assert_eq!(stop["error_detail"]["request_id"], "req_own1", "{stop}");
    assert!(stop.get("instance_problem").is_none(), "{stop}");
    let (_, me) = get_text(&ts, &sam_cookie, "/api/me/bot").await;
    let me: Value = serde_json::from_str(&me).unwrap();
    assert_eq!(
        me["key"]["own"]["last_problem"]["message"], OWN_SAID,
        "{me}"
    );
    let (_, body) = get_text(&ts, &owner, "/api/admin/provider/failures").await;
    assert!(!body.contains(OWN_SAID), "{body}");
    assert!(!body.contains("SAMSOWNKEY"), "{body}");
}

#[tokio::test]
async fn a_follow_up_is_never_stranded_by_a_run_ending_meanwhile_or_a_crash() {
    use clax_store::flags::Flag;
    let fake = FakeMessages::start(vec![Turn::finish("Answer to Sam.")]).await;
    let (ts, driver) = held_daemon(&fake).await;
    let mut bus = ts.state.events.subscribe();
    let owner = ts.owner_cookie();
    let id_of = |v: &Value| v["id"].as_str().unwrap().to_string();
    let aid = id_of(&ts.publish("Thread", &[("index.html", "<p>hi</p>")]).await["artifact"]);
    let (tid, t2, t3) = (
        id_of(&ts.thread(&aid, 1, "Make it blue.").await),
        id_of(&ts.thread(&aid, 1, "Make it red.").await),
        id_of(&ts.thread(&aid, 1, "Make it green.").await),
    );
    let sam = ts.person("Sam").await;
    let st = ts.store.clone();
    let p = sam.public_id.clone();
    tokio::task::spawn_blocking(move || {
        st.set_flags(&AuditCtx::DAEMON, &p, &[(Flag::Claxbot, true)])
            .unwrap()
    })
    .await
    .unwrap();
    let db = ts.home.db_path();
    // A run's end committed, as the driver commits it; what follows the
    // commit (its working(false) and follow-ups) is not run.
    let end = |rid: &str| {
        let c = rusqlite::Connection::open(&db).unwrap();
        c.busy_timeout(std::time::Duration::from_secs(10)).unwrap();
        c.execute(
            "UPDATE bot_runs SET status = 'finished', ended_at = updated_at WHERE id = ?1",
            rusqlite::params![rid],
        )
        .unwrap();
    };
    let send = |t: &str| {
        let (client, url, cookie, body) = (
            ts.client.clone(),
            format!("{}/api/bot/runs", ts.base),
            owner.clone(),
            json!({"thread_ids": [t], "artifact_id": aid}),
        );
        async move {
            let res = client
                .post(url)
                .header("cookie", cookie)
                .json(&body)
                .send()
                .await
                .unwrap();
            assert_eq!(res.status(), 201);
            id_of(&res.json::<Value>().await.unwrap()["run"])
        }
    };
    let comment = |cookie: String, t: &str, body: &'static str| {
        let (client, url) = (
            ts.client.clone(),
            format!("{}/api/artifacts/{aid}/threads/{t}/comments", ts.base),
        );
        async move {
            let res = client
                .post(url)
                .header("cookie", cookie)
                .json(&json!({"body": body}))
                .send()
                .await
                .unwrap();
            let (s, v) = clax_testkit::remotes::json_of(res).await;
            assert_eq!(s, 201, "{v}");
            v
        }
    };
    // A run that ended before the comment is checked: the comment starts
    // its run at once, queueing nothing.
    let first = send(&tid).await;
    end(&first);
    let v = comment(owner.clone(), &tid, "And bold, please.").await;
    let second = v["run"]["id"].as_str().expect("a run at once").to_string();
    assert!(v["run"].get("queued").is_none(), "{v}");
    assert!(ts.store.follow_ups(&tid).unwrap().is_empty());
    // Sam comments while it works, and is queued; it ends, and the process
    // stops before its follow-ups start.
    let v = comment(
        format!("clax_viewer={}", sam.cookie),
        &tid,
        "Sam: italic too.",
    )
    .await;
    assert_eq!(v["run"], json!({"id": second, "queued": true}));
    end(&second);
    // Two more threads with someone queued: one deleted, one resolved.
    for t in [&t2, &t3] {
        let r = send(t).await;
        assert!(comment(owner.clone(), t, "Waiting.").await["run"]["queued"] == true);
        end(&r);
    }
    let res = ts
        .authed(
            ts.client
                .delete(format!("{}/api/artifacts/{aid}/threads/{t2}", ts.base)),
        )
        .send()
        .await
        .unwrap();
    assert!(res.status().is_success(), "{}", res.status());
    assert!(ts.store.follow_ups(&t2).unwrap().is_empty());
    let res = ts
        .authed(ts.client.post(format!(
            "{}/api/artifacts/{aid}/threads/{t3}/resolve",
            ts.base
        )))
        .send()
        .await
        .unwrap();
    assert!(res.status().is_success(), "{}", res.status());
    assert_eq!(ts.store.follow_ups(&t3).unwrap(), ["*owner"]);
    // The next driver to start starts Sam's run, and drops the resolved
    // thread's queue.
    clax_server::bot::start_driver(&driver);
    let third = when(&mut bus, || {
        ts.store
            .runs_for_thread(&tid, 10)
            .unwrap()
            .into_iter()
            .find(|r| r.id != first && r.id != second)
    })
    .await;
    assert_eq!(third.person, sam.public_id);
    let all = events(&ts, &third.id, None).await;
    assert_eq!(all.last().unwrap().2["run"]["status"], "finished");
    assert!(ts.store.follow_ups(&tid).unwrap().is_empty());
    assert!(ts.store.follow_ups(&t3).unwrap().is_empty());
    assert_eq!(ts.store.runs_for_thread(&t3, 10).unwrap().len(), 1);
}

#[tokio::test]
async fn a_runs_clax_json_that_changes_the_declaration_is_its_makers() {
    use clax_bot::BotHost;
    use clax_store::bot_runs::{NewRun, RequestKind};
    use clax_store::credits::KeySource;
    use clax_store::flags::Flag;
    let ts = TestServer::spawn().await;
    let id_of = |v: &Value| v["id"].as_str().unwrap().to_string();
    let aid = id_of(&ts.publish("Owner's", &[("index.html", "<p>hi</p>")]).await["artifact"]);
    let tid = id_of(&ts.thread(&aid, 1, "Store the runs.").await);
    let vic = ts.person("Vic").await.public_id;
    let st = ts.store.clone();
    let (a, t, v) = (aid.clone(), tid.clone(), vic.clone());
    let run = tokio::task::spawn_blocking(move || {
        let edits = clax_core::rights::Rights::parse(&json!([
            {"type": "clax-artifacts", "actions": ["read", "update"], "locations": ["*"]},
            {"type": "clax-comments", "actions": ["read", "reply"], "locations": ["*"]},
        ]))
        .unwrap();
        st.set_person_rights(&AuditCtx::DAEMON, &v, Some(edits))
            .unwrap();
        st.set_flags(&AuditCtx::DAEMON, &v, &[(Flag::Claxbot, true)])
            .unwrap();
        st.create_run(
            &clax_bot::run::bot_ctx(&v),
            NewRun {
                artifact_id: a,
                person: v.clone(),
                request: RequestKind::Thread,
                thread_ids: vec![t],
                model: "claude-sonnet-5-5".into(),
                key_source: KeySource::Instance,
                base_version: 1,
                agent_grant: None,
                web: String::new(),
            },
        )
        .unwrap()
    })
    .await
    .unwrap();
    let host = clax_server::bot::ServerHost::new(ts.state.clone());
    let audit = clax_bot::run::bot_ctx(&vic);
    let cx = clax_bot::OpCtx::new(&run, &audit, 900_000, 1, 0);
    let draft = |manifest: &str| clax_bot::host::PublishDraft {
        files: vec![
            clax_bot::host::PublishFile {
                path: "index.html".into(),
                content: b"<p>runs</p>".to_vec(),
                content_type: "text/html".into(),
            },
            clax_bot::host::PublishFile {
                path: "clax.json".into(),
                content: manifest.as_bytes().to_vec(),
                content_type: "application/json".into(),
            },
        ],
        if_version: 1,
        note: None,
        addresses: vec![],
    };
    let code = |r: Result<clax_bot::host::WritePlan<'_>, clax_bot_sandbox::HostError>| match r {
        Ok(_) => "planned".to_string(),
        Err(e) => e.code,
    };
    // Vic edits the owner's page; declaring db there is the owner's.
    assert_eq!(
        code(
            host.plan_publish(&cx, draft(r#"{"capabilities": {"db": {}}}"#))
                .await
        ),
        "admin_only"
    );
    // The declaration in force, as the file, is an edit like any other.
    assert_eq!(
        code(
            host.plan_publish(&cx, draft(r#"{"capabilities": {}}"#))
                .await
        ),
        "planned"
    );
    let in_force = r#"{"contract": "clax@1.0", "capabilities": {}}"#;
    assert_eq!(
        code(host.plan_publish(&cx, draft(in_force)).await),
        "planned"
    );
    // Another clax@ root is the owner's.
    let Err(e) = host
        .plan_publish(
            &cx,
            draft(r#"{"contract": "clax@2.0", "capabilities": {}}"#),
        )
        .await
    else {
        panic!("refused");
    };
    assert_eq!(
        (e.code.as_str(), e.message.as_str()),
        ("admin_only", clax_server::bot::ADMIN_ONLY)
    );
    // Under a page that stores the legacy root, the same file names its
    // first clax@ root: Vic's to publish.
    ts.store
        .make_legacy_for_test(&clax_core::ArtifactId::parse(&aid).unwrap(), 1);
    assert_eq!(
        code(host.plan_publish(&cx, draft(in_force)).await),
        "planned"
    );
    // With a capability the page does not declare, the owner's: the
    // refusal says to name clax@1.0 with the capabilities in force.
    let Err(e) = host
        .plan_publish(
            &cx,
            draft(r#"{"contract": "clax@1.0", "capabilities": {"db": {}}}"#),
        )
        .await
    else {
        panic!("refused");
    };
    assert_eq!(
        (e.code.as_str(), e.message.as_str()),
        ("admin_only", clax_server::bot::ADMIN_ONLY_LEGACY)
    );
    assert!(
        e.message.contains("\"contract\": \"clax@1.0\""),
        "{}",
        e.message
    );
}

/// A page published before manifests keeps its capabilities in the
/// artifact alone; a run's draft of it holds a `clax.json` declaring them
/// with no root contract, so an editor's run that adds `clax@1.0` to it
/// moves the page with the capabilities it has.
#[tokio::test]
async fn an_editors_run_names_clax_root_on_a_page_whose_capabilities_no_file_holds() {
    use clax_store::flags::Flag;
    let fake = FakeMessages::start(vec![]).await;
    let ts = daemon(&fake).await;
    let id_of = |v: &Value| v["id"].as_str().unwrap().to_string();
    let aid = id_of(
        &ts.publish(
            "Board",
            &[
                ("index.html", "<p>hi</p>"),
                (
                    "clax.json",
                    r#"{"contract": "clax@1.0", "capabilities": {"db": {}}}"#,
                ),
            ],
        )
        .await["artifact"],
    );
    let id = clax_core::ArtifactId::parse(&aid).unwrap();
    // Version 1 as one published before manifests: no clax.json, the
    // capabilities in the artifact's row.
    ts.store.make_legacy_for_test(&id, 1);
    let stored = || ts.store.get_artifact(&id).unwrap().unwrap();
    assert_eq!(stored().capabilities, json!({"db": {}}));
    assert!(
        !ts.store
            .get_version(&id, 1)
            .unwrap()
            .unwrap()
            .files
            .contains_key("clax.json")
    );
    let tid = id_of(&ts.thread(&aid, 1, "Say hello.").await);
    let vic = ts.person("Vic").await;
    let st = ts.store.clone();
    let v = vic.public_id.clone();
    tokio::task::spawn_blocking(move || {
        let edits = clax_core::rights::Rights::parse(&json!([
            {"type": "clax-artifacts", "actions": ["read", "update"], "locations": ["*"]},
            {"type": "clax-comments", "actions": ["read", "write", "reply", "send"], "locations": ["*"]},
        ]))
        .unwrap();
        st.set_person_rights(&AuditCtx::DAEMON, &v, Some(edits))
            .unwrap();
        st.set_flags(&AuditCtx::DAEMON, &v, &[(Flag::Claxbot, true)])
            .unwrap();
    })
    .await
    .unwrap();
    // The run reads the clax.json its draft holds, names no contract in
    // it, and adds clax@1.0, the capabilities as it found them.
    let code = "const m = JSON.parse(await clax.files.read('clax.json'));
         if (m.contract !== undefined) throw new Error('seeded with a contract');
         await clax.files.write('clax.json', JSON.stringify({contract: 'clax@1.0', capabilities: m.capabilities}));
         await clax.files.replace('index.html', 'hi', 'hello');
         const p = await clax.draft.publish({note: 'Says hello'});
         return p.version;";
    let fake = FakeMessages::start(vec![
        Turn::script("tu_1", "Say hello under clax@1.0", code),
        Turn::finish("Said hello."),
    ])
    .await;
    ts.store
        .set_bot_settings(&AuditCtx::DAEMON, &on_fake(&fake.base))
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
    let res = ts
        .client
        .post(format!("{}/api/bot/runs", ts.base))
        .header("cookie", format!("clax_viewer={}", vic.cookie))
        .json(&json!({"thread_ids": [tid], "artifact_id": aid}))
        .send()
        .await
        .unwrap();
    let (s, v) = clax_testkit::remotes::json_of(res).await;
    assert_eq!(s, 201, "{v}");
    let rid = v["run"]["id"].as_str().unwrap().to_string();
    let all = events(&ts, &rid, None).await;
    let end = &all.last().unwrap().2;
    assert_eq!(end["run"]["status"], "finished", "{end}");
    // Version 2 is Vic's, under clax@1.0, with db as it was.
    let a = stored();
    assert_eq!(a.current_version, 2);
    assert_eq!(a.contract_version, "clax@1.0");
    assert_eq!(a.capabilities, json!({"db": {}}));
    let (bytes, _) = ts
        .store
        .read_file_async(&id, 2, "clax.json")
        .await
        .unwrap()
        .unwrap();
    let m = clax_core::manifest::parse(&bytes).unwrap();
    assert_eq!(
        (
            m.contract.map(clax_core::contract::root_wire),
            m.capabilities
        ),
        (Some("clax@1.0".to_string()), json!({"db": {}}))
    );
}

/// A run is told of a clax its page cannot frame: of its shell address in a
/// script by a note of the draft's check, which passes, and by its publish;
/// of the address the prompt has it make, undeclared, by the publish alone;
/// and, once it declares the clax, that the other does not share yet, with
/// nothing said of a link beside the frame.
#[tokio::test]
async fn a_run_is_told_of_a_clax_its_page_cannot_frame() {
    let fake = FakeMessages::start(vec![]).await;
    let ts = daemon(&fake).await;
    let id_of = |v: &Value| v["id"].as_str().unwrap().to_string();
    let game = id_of(&ts.publish("Game", &[("index.html", "<p>game</p>")]).await["artifact"]);
    let aid = id_of(&ts.publish("Gallery", &[("index.html", "<p>hi</p>")]).await["artifact"]);
    let tid = id_of(&ts.thread(&aid, 1, "Show the game.").await);
    let shell = format!("http://localhost:{}/a/{game}", ts.addr.port());
    let root = format!("http://{}/", ts.site_host(&game));
    let made =
        format!("location.protocol + \"//\" + location.host.replace(/^[^.]+/, \"{game}\") + \"/\"");
    let turn = |id: &str, edit: &str| {
        Turn::script(
            id,
            "Frame it",
            &format!(
                "{edit}
                 const r = await clax.draft.check();
                 const of = (l) => l.filter((x) => x.rule === 'frame').map((x) => x.message);
                 const p = await clax.draft.publish({{note: 'Shows the game'}});
                 await clax.threads.reply('{tid}', JSON.stringify([of(r.problems), of(r.notes), p.warnings ?? []]));"
            ),
        )
    };
    let fake = FakeMessages::start(vec![
        turn(
            "tu_1",
            &format!(
                "await clax.files.replace('index.html', '<p>hi</p>', '<iframe id=f></iframe><script>f.src = \"{shell}\"</script>');"
            ),
        ),
        turn(
            "tu_2",
            &format!("await clax.files.replace('index.html', '\"{shell}\"', '{made}');"),
        ),
        turn(
            "tu_3",
            &format!(
                "await clax.files.replace('index.html', '<iframe', '<a href=\"{shell}\">Open</a><iframe');
                 await clax.files.write('clax.json', JSON.stringify({{contract: 'clax@1.0', capabilities: {{frame: {{sites: ['{game}']}}}}}}));"
            ),
        ),
        Turn::finish("Shown."),
    ])
    .await;
    model(&ts, &fake).await;
    run_to_end(&ts, &ts.owner_cookie(), &aid, &tid).await;
    let t = ts.store.get_thread(&tid).unwrap().unwrap();
    let said: Vec<[Vec<String>; 3]> = t
        .comments
        .iter()
        .filter_map(|c| serde_json::from_str(&c.body).ok())
        .collect();
    let [by_shell, undeclared, declared] = &said[..] else {
        panic!("{:?}", t.comments);
    };
    let [problems, notes, told] = by_shell;
    assert_eq!((problems.len(), notes.len()), (0, 1), "{by_shell:?}");
    assert!(
        notes[0].contains(&format!("by its shell address, {shell},"))
            && notes[0].contains(&format!("frame its site root, {root};")),
        "{notes:?}"
    );
    assert_eq!(told, &[format!("index.html: {}", notes[0])]);
    let [problems, notes, told] = undeclared;
    assert_eq!((problems.len(), notes.len()), (0, 0), "{undeclared:?}");
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(
        told[0].starts_with(&format!(
            "index.html: this page names clax {game}, which this version does not declare"
        )),
        "{told:?}"
    );
    let [problems, notes, told] = declared;
    assert_eq!((problems.len(), notes.len()), (0, 0), "{declared:?}");
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(
        told[0].starts_with(&format!("clax {game} does not yet let this clax show it")),
        "{told:?}"
    );
}

/// A run's event stream opened by an owner browser session ends when
/// `clax logout` ends the session, as the event streams and sockets do.
#[tokio::test]
async fn a_runs_events_end_when_the_owner_logs_out() {
    use clax_bot::{Event, EventSink};
    let fake = FakeMessages::start(vec![]).await;
    let ts = daemon(&fake).await;
    let aid = ts.publish("Notes", &[("index.html", "<p>hi</p>")]).await["artifact"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let run = ts
        .store
        .create_run(
            &clax_bot::run::bot_ctx("*owner"),
            clax_store::bot_runs::NewRun {
                artifact_id: aid,
                person: "*owner".into(),
                request: clax_store::bot_runs::RequestKind::Thread,
                thread_ids: vec![],
                model: "claude-sonnet-5-5".into(),
                key_source: clax_store::credits::KeySource::Instance,
                base_version: 1,
                agent_grant: None,
                web: String::new(),
            },
        )
        .unwrap();
    let res = reqwest::Client::new()
        .get(format!("{}/api/bot/runs/{}/events", ts.base, run.id))
        .header("cookie", ts.owner_cookie())
        .header(clax_http::local_trust::PROOF_HEADER, ts.owner_proof())
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let mut body = res.bytes_stream();
    ts.state.bot.events.emit(
        &run.id,
        1,
        1,
        Event::StepStarted {
            kind: clax_store::bot_runs::StepKind::Turn,
        },
    );
    let first = within("the first event", body.next())
        .await
        .expect("open")
        .unwrap();
    assert!(String::from_utf8_lossy(&first).contains("step_started"));
    let res = ts
        .authed(ts.client.delete(format!("{}/api/browser-login", ts.base)))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    within("the run's events' end at logout", async {
        while let Some(chunk) = body.next().await {
            if chunk.is_err() {
                break;
            }
        }
    })
    .await;
}

#[tokio::test]
async fn a_run_keeps_the_web_shape_its_person_had_when_it_started() {
    use clax_core::ArtifactId;
    use clax_server::routes::bot::{Sender, start_run};
    use clax_store::bot_runs::RequestKind;
    use clax_store::roles::OWNER;
    let fake = FakeMessages::start(vec![]).await;
    let ts = daemon(&fake).await;
    let id_of = |v: &Value| v["id"].as_str().unwrap().to_string();
    let aid = id_of(&ts.publish("Web", &[("index.html", "<p>hi</p>")]).await["artifact"]);
    let (t1, t2) = (
        id_of(&ts.thread(&aid, 1, "Find the latest figures.").await),
        id_of(&ts.thread(&aid, 1, "And the year before.").await),
    );
    ts.store
        .set_bot_settings(
            &AuditCtx::DAEMON,
            &[(Setting::WebSearchEnabled, Some(json!(true)))],
        )
        .unwrap();
    let bot = clax_http::bot::Bot {
        kek: ts.state.bot.kek.clone(),
        web_configured: clax_bot::web::WebShape::BOTH,
        ..Default::default()
    };
    let sender = Sender {
        person: OWNER.into(),
        agent_grant: None,
    };
    let aid = ArtifactId::parse(&aid).unwrap();
    let start = |tid: &str| {
        start_run(
            &ts.store,
            &bot,
            &AuditCtx::DAEMON,
            &sender,
            &aid,
            RequestKind::Thread,
            vec![tid.to_string()],
        )
        .unwrap()
    };
    let run = start(&t1);
    assert_eq!(ts.store.run(&run.id).unwrap().unwrap().web, "search");
    // A person who chose web off gets a run without it.
    ts.store
        .set_web_choice(&AuditCtx::DAEMON, OWNER, false)
        .unwrap();
    let run = start(&t2);
    assert_eq!(ts.store.run(&run.id).unwrap().unwrap().web, "");
}

#[tokio::test]
async fn a_daemons_driver_keeps_why_its_own_hosts_cannot_be_named() {
    // A public origin that names no host, which config loading refuses,
    // put below it: the driver's source is off and the routes' state
    // says why.
    let mut bot = None;
    let ts = TestServer::spawn_with(|s| {
        let mut h = clax_http::hosted::Hosted::new("https://clax.example", None).unwrap();
        h.origin = "not an origin".into();
        s.hosted = Some(std::sync::Arc::new(h));
        let _driver = clax_server::bot::driver(s);
        bot = Some(s.bot.clone());
    })
    .await;
    let bot = bot.unwrap();
    assert!(
        !clax_server::bot::web_configured(&ts.store, &bot)
            .unwrap()
            .any()
    );
    let v = clax_server::routes::admin::web_view(&ts.store, &bot).unwrap();
    assert_eq!(
        v["configured"],
        json!({"search": false, "fetch": false}),
        "{v}"
    );
    let why = v["unavailable"].as_str().unwrap_or_default();
    assert!(why.contains("\"not an origin\""), "{v}");
}

#[tokio::test]
async fn a_host_source_that_cannot_run_here_reads_not_configured_and_says_why() {
    use clax_bot::web::WebCheck;
    let fake = FakeMessages::start(vec![]).await;
    let ts = daemon(&fake).await;
    let bot = clax_http::bot::Bot {
        web_configured: clax_bot::web::WebShape::BOTH,
        ..Default::default()
    };
    // With web use off, deciding it asks for no check of the source.
    assert_eq!(
        clax_server::bot::web_configured(&ts.store, &bot).unwrap(),
        clax_bot::web::WebShape::BOTH
    );
    assert!(!bot.web_check.take_wanted(), "no check while web is off");
    // With search on, every decision asks for one, until one answers.
    ts.store
        .set_bot_settings(
            &AuditCtx::DAEMON,
            &[(Setting::WebSearchEnabled, Some(json!(true)))],
        )
        .unwrap();
    assert_eq!(
        clax_server::bot::web_configured(&ts.store, &bot).unwrap(),
        clax_bot::web::WebShape::BOTH
    );
    assert!(bot.web_check.take_wanted(), "a check is asked for");
    let v = clax_server::routes::admin::web_view(&ts.store, &bot).unwrap();
    assert_eq!(
        (&v["configured"], &v["unavailable"], &v["checking"]),
        (
            &json!({"search": true, "fetch": true}),
            &Value::Null,
            &json!(false)
        )
    );
    bot.web_check.set(WebCheck::Checking);
    let v = clax_server::routes::admin::web_view(&ts.store, &bot).unwrap();
    assert_eq!(
        (&v["configured"], &v["checking"]),
        (&json!({"search": true, "fetch": true}), &json!(true))
    );
    // Once the host found its source cannot run where it runs (the
    // Worker's AI binding under `wrangler dev --local`), it is not
    // configured, and the admin's view says why.
    bot.web_check.set(WebCheck::Unusable(
        "the AI binding needs to be run remotely".into(),
    ));
    assert!(
        !clax_server::bot::web_configured(&ts.store, &bot)
            .unwrap()
            .any()
    );
    let v = clax_server::routes::admin::web_view(&ts.store, &bot).unwrap();
    assert_eq!(
        (&v["configured"], &v["checking"]),
        (&json!({"search": false, "fetch": false}), &json!(false))
    );
    assert_eq!(v["unavailable"], "the AI binding needs to be run remotely");
}

/// Turns search and fetch on at `/admin` and sets the Cloudflare account
/// ID and token, so the daemon's web use is configured.
async fn web_on(ts: &TestServer) {
    for (path, body) in [
        (
            "/api/admin/web",
            json!({"search": {"enabled": true}, "fetch": {"enabled": true},
                   "cloudflare": {"account_id": "0123456789abcdef0123456789abcdef"}}),
        ),
        (
            "/api/admin/web/token",
            json!({"token": "cf-token-for-tests-1234"}),
        ),
    ] {
        let res = ts
            .client
            .put(format!("{}{path}", ts.base))
            .header("cookie", ts.owner_cookie())
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 200, "{path}");
    }
}

/// Starts a run on a new thread of a new page, returning its ID.
async fn start_web_run(ts: &TestServer) -> String {
    let aid = ts.publish("Web", &[("index.html", "<p>hi</p>")]).await["artifact"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let tid = ts.thread(&aid, 1, "What is Rust?").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let res = ts
        .client
        .post(format!("{}/api/bot/runs", ts.base))
        .header("cookie", ts.owner_cookie())
        .json(&json!({"thread_ids": [tid], "artifact_id": aid}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 201);
    let run: Value = res.json().await.unwrap();
    run["run"]["id"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn a_daemon_run_searches_and_fetches_through_its_web_source_and_is_charged() {
    let fake = FakeMessages::start(vec![
        Turn::script(
            "tu_1",
            "Search and read",
            "const s = await clax.web.search('rust');
             const p = await clax.web.fetch(s.results[0].url);
             return p.text;",
        ),
        Turn::finish("Rust is a language."),
    ])
    .await;
    let web = std::sync::Arc::new(
        clax_bot::web::FakeWebSource::from_fixtures(&json!({
            "searches": {"rust": [{"url": "https://rust-lang.org/", "title": "Rust"}]},
            "pages": {"https://rust-lang.org/": {"status": 200, "content_type": "text/markdown",
                                                 "text": "# Rust\n\nA language."}}
        }))
        .unwrap(),
    );
    let w = web.clone();
    let ts = TestServer::spawn_with(move |s| {
        let d = clax_server::bot::driver_with_web(s, w);
        clax_server::bot::start_driver(&d);
    })
    .await;
    ts.store
        .set_bot_settings(
            &AuditCtx::DAEMON,
            &[(Setting::BaseUrl, Some(json!(fake.base)))],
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
    web_on(&ts).await;
    let rid = start_web_run(&ts).await;
    assert_eq!(ts.store.run(&rid).unwrap().unwrap().web, "search,fetch");
    let all = events(&ts, &rid, None).await;
    assert_eq!(all.last().map(|(_, e, _)| e.as_str()), Some("run_end"));
    assert_eq!(
        web.calls(),
        [
            ("search".to_string(), "rust".to_string()),
            ("fetch".to_string(), "https://rust-lang.org/".to_string())
        ]
    );
    // The page's text reached the model.
    let sent = serde_json::to_string(&fake.requests()).unwrap();
    assert!(sent.contains("A language."), "{sent}");
    // Both calls are charged to the run.
    let web_rows: Vec<_> = ts
        .store
        .usage_of_run(&rid)
        .unwrap()
        .into_iter()
        .filter(|r| r.line.starts_with("web."))
        .collect();
    assert_eq!(web_rows.len(), 2, "{web_rows:?}");
    assert!(web_rows.iter().all(|r| r.credits_milli > 0), "{web_rows:?}");
}

#[tokio::test]
async fn a_token_cleared_between_a_runs_start_and_its_first_web_call_refuses_web_disabled() {
    let fake = FakeMessages::start(vec![
        Turn::script(
            "tu_1",
            "Search",
            "try { await clax.web.search('rust'); return 'searched'; } catch (e) { return e.code; }",
        ),
        Turn::finish("I could not search."),
    ])
    .await;
    // The daemon's own source: no fixtures, so Cloudflare's, which is
    // never reached here.
    let (ts, driver) = held_daemon(&fake).await;
    web_on(&ts).await;
    let rid = start_web_run(&ts).await;
    assert_eq!(ts.store.run(&rid).unwrap().unwrap().web, "search,fetch");
    let res = ts
        .client
        .delete(format!("{}/api/admin/web/token", ts.base))
        .header("cookie", ts.owner_cookie())
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    clax_server::bot::start_driver(&driver);
    let all = events(&ts, &rid, None).await;
    assert_eq!(all.last().map(|(_, e, _)| e.as_str()), Some("run_end"));
    let sent = serde_json::to_string(&fake.requests()).unwrap();
    assert!(sent.contains("web_disabled"), "{sent}");
    assert!(
        ts.store
            .usage_of_run(&rid)
            .unwrap()
            .iter()
            .all(|r| !r.line.starts_with("web.")),
        "nothing charged"
    );
}

/// One run whose step, as the store keeps it, does not read fails no page:
/// the person's usage, the run listing and the run's own view answer
/// without that step, and every other run reads as before.
#[tokio::test]
async fn a_run_whose_step_does_not_read_fails_no_usage_page_and_no_listing() {
    let fake = FakeMessages::start(vec![Turn::finish("First."), Turn::finish("Second.")]).await;
    let ts = daemon(&fake).await;
    let aid = ts.publish("Notes", &[("index.html", "<p>hi</p>")]).await["artifact"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let mut runs = Vec::new();
    for text in ["One?", "Two?"] {
        let tid = ts.thread(&aid, 1, text).await["id"]
            .as_str()
            .unwrap()
            .to_string();
        let res = ts
            .client
            .post(format!("{}/api/bot/runs", ts.base))
            .header("cookie", ts.owner_cookie())
            .json(&json!({"thread_ids": [tid], "artifact_id": aid}))
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 201);
        let run: Value = res.json().await.unwrap();
        let rid = run["run"]["id"].as_str().unwrap().to_string();
        let all = events(&ts, &rid, None).await;
        assert_eq!(all.last().unwrap().2["run"]["status"], "finished");
        runs.push(rid);
    }
    let changed = rusqlite::Connection::open(ts.home.db_path())
        .unwrap()
        .execute(
            "UPDATE bot_steps SET payload_json = '{\"te' WHERE run_id = ?1 AND n = 1",
            rusqlite::params![runs[0]],
        )
        .unwrap();
    assert_eq!(changed, 1);
    let get = |path: String| {
        let ts = &ts;
        async move {
            let res = ts
                .client
                .get(format!("{}{path}", ts.base))
                .header("cookie", ts.owner_cookie())
                .send()
                .await
                .unwrap();
            let status = res.status().as_u16();
            (status, res.json::<Value>().await.unwrap())
        }
    };
    let (s, usage) = get("/api/me/usage".into()).await;
    assert_eq!(s, 200, "{usage}");
    let (s, listed) = get(format!("/api/bot/runs?artifact={aid}")).await;
    assert_eq!(s, 200, "{listed}");
    let (s, one) = get(format!("/api/bot/runs/{}", runs[0])).await;
    assert_eq!(s, 200, "{one}");
    assert!(
        one["steps"].as_array().unwrap().iter().all(|s| s["n"] != 1),
        "{one}"
    );
    let (s, two) = get(format!("/api/bot/runs/{}", runs[1])).await;
    assert_eq!(s, 200, "{two}");
    assert_eq!(two["steps"][0]["n"], 1, "{two}");
}
