//! A decision the daemon holds for the owner's browser while an agent is
//! live (`clax_core::confirm`): the tools' client hands the 202 back as
//! `confirmation_pending` for an agent to wait on, and the CLI's tool
//! commands' client waits for the owner's answer and makes the call again.

use clax_core::model::Session;
use clax_mcp::ClaxTools;
use clax_mcp::client::{ClientError, DaemonClient};
use clax_mcp::tools::{
    AccessKind, CommentsDeleteArgs, DeleteArgs, GrantAccessArgs, TagDeleteArgs,
};
use clax_testkit::TestServer;
use reqwest::Method;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use serde_json::{Value, json};
use std::sync::Mutex;
use tokio::sync::mpsc::UnboundedSender;

/// Where [`told`] sends each line it is given.
static TOLD: Mutex<Option<UnboundedSender<String>>> = Mutex::new(None);

fn told(line: &str) {
    if let Some(tx) = TOLD.lock().unwrap().as_ref() {
        let _ = tx.send(line.to_string());
    }
}

/// A page, and an agent session live on `ts`.
async fn page_with_an_agent_live(ts: &TestServer) -> String {
    let aid = ts.publish("Held", &[("index.html", "<h1>hi</h1>")]).await["artifact"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    ts.register_session("claude", "conf-1").await;
    aid
}

#[tokio::test]
async fn a_held_decision_comes_back_as_confirmation_pending() {
    let ts = TestServer::spawn().await;
    let aid = page_with_an_agent_live(&ts).await;
    let by_hand = DaemonClient::with_channel(ts.base.clone(), ts.token.clone(), None, false);
    let err = by_hand
        .patch(&aid, &json!({"site_access": "world"}))
        .await
        .unwrap_err();
    let ClientError::Api { status, error } = err else {
        panic!("{err}");
    };
    assert_eq!(status, 202);
    assert_eq!(error["code"], "confirmation_pending");
    let url = error["confirm_url"].as_str().unwrap();
    assert_eq!(error["message"], format!("Confirm in your browser: {url}"));
    assert!(
        error["confirmation_id"]
            .as_str()
            .unwrap()
            .starts_with("cf_")
    );
    assert_ne!(
        ts.site_get_anon(&aid, "/").await.status(),
        200,
        "nothing changed"
    );
}

/// A tool's answer.
fn answer(r: &CallToolResult) -> Value {
    assert!(r.is_error != Some(true), "{r:?}");
    serde_json::from_str(&r.content[0].as_text().unwrap().text).unwrap()
}

/// Each tool that deletes or grants answers `confirmation_pending` and
/// changes nothing, then does it when called again with the ID the owner
/// approved.
#[tokio::test]
async fn the_tools_that_delete_and_grant_wait_for_the_owner() {
    let ts = TestServer::spawn().await;
    let s: Session =
        serde_json::from_value(ts.register_session("claude", "held-tools").await).unwrap();
    let t = ClaxTools::new(
        DaemonClient::new(ts.base.clone(), ts.token.clone(), Some(s.id.clone())),
        format!("http://localhost:{}", ts.addr.port()),
        Some(s),
        ts.home.log_path(),
    );
    let body = json!({"contract": "clax@1.0", "title": "Weather",
        "capabilities": {"net": {"hosts": ["a.example.com"]}},
        "files": {"index.html": {"content": "<p>x</p>"}}});
    let (status, v) = ts
        .token_call(Method::POST, "/api/artifacts", body, None)
        .await;
    assert_eq!(status, 201, "{v}");
    let aid = v["artifact"]["id"].as_str().unwrap().to_string();
    ts.approve(&aid).await;
    let net = format!("/api/artifacts/{aid}/net-grants");
    ts.token_call(Method::DELETE, &net, json!(null), None).await;
    let thread = ts.thread(&aid, 1, "@agent drop this").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (status, v) = ts
        .token_call(Method::POST, "/api/tags", json!({"name": "Old"}), None)
        .await;
    assert!(status < 300, "{v}");

    // The page itself goes last.
    for tool in ["grant_access", "comments_delete", "tag_delete", "delete"] {
        let call = async |confirmation_id: Option<String>| {
            let url_or_id = aid.clone();
            answer(
                &match tool {
                    "grant_access" => {
                        t.grant_access(Parameters(GrantAccessArgs {
                            url_or_id,
                            kind: AccessKind::Network,
                            hosts: Some(vec!["a.example.com".into()]),
                            source: None,
                            confirmation_id,
                        }))
                        .await
                    }
                    "comments_delete" => {
                        t.comments_delete(Parameters(CommentsDeleteArgs {
                            url_or_id,
                            thread_id: thread.clone(),
                            confirmation_id,
                        }))
                        .await
                    }
                    "tag_delete" => {
                        t.tag_delete(Parameters(TagDeleteArgs {
                            tag: "old".into(),
                            confirmation_id,
                        }))
                        .await
                    }
                    _ => {
                        t.delete(Parameters(DeleteArgs {
                            url_or_id,
                            confirmation_id,
                        }))
                        .await
                    }
                }
                .unwrap(),
            )
        };
        let done = async || match tool {
            "grant_access" => {
                let (_, v) = ts.token_call(Method::GET, &net, json!(null), None).await;
                v["grants"] != json!([])
            }
            "comments_delete" => {
                let path = format!("/api/artifacts/{aid}/threads/{thread}");
                ts.token_call(Method::GET, &path, json!(null), None).await.0 == 404
            }
            "tag_delete" => {
                let (_, v) = ts
                    .token_call(Method::GET, "/api/tags", json!(null), None)
                    .await;
                v["tags"] == json!([])
            }
            _ => {
                let path = format!("/api/artifacts/{aid}");
                ts.token_call(Method::GET, &path, json!(null), None).await.0 != 200
            }
        };
        let v = call(None).await;
        assert_eq!(v["status"], "confirmation_pending", "{tool}: {v}");
        assert_eq!(v["call_again"], true, "{tool}: {v}");
        let id = v["confirmation_id"].as_str().unwrap().to_string();
        assert!(
            v["url"].as_str().unwrap().ends_with(&format!("={id}")),
            "{v}"
        );
        assert!(!done().await, "{tool}: nothing changed");
        ts.confirm(&id, true).await;
        let v = call(Some(id)).await;
        assert_ne!(v["status"], "confirmation_pending", "{tool}: {v}");
        assert!(done().await, "{tool}: {v}");
    }
}

#[tokio::test]
async fn the_clis_tool_client_waits_for_the_owner_and_makes_the_call_again() {
    let ts = TestServer::spawn().await;
    let aid = page_with_an_agent_live(&ts).await;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    *TOLD.lock().unwrap() = Some(tx);
    let waiting = DaemonClient::with_channel(ts.base.clone(), ts.token.clone(), None, false)
        .waiting_for_confirmations(told);
    let call = {
        let aid = aid.clone();
        tokio::spawn(async move { waiting.patch(&aid, &json!({"site_access": "world"})).await })
    };
    let line = rx.recv().await.unwrap();
    let id = line
        .rsplit_once("confirm=")
        .map(|(_, id)| id.to_string())
        .unwrap_or_else(|| panic!("{line}"));
    assert!(
        line.starts_with("Confirm in your browser: http://"),
        "{line}"
    );
    ts.confirm(&id, true).await;
    let v = call.await.unwrap().unwrap();
    assert_eq!(v["artifact"]["site_access"], "world", "{v}");
    assert_eq!(ts.site_get_anon(&aid, "/").await.status(), 200);
    assert!(rx.try_recv().is_err(), "one line");
}
