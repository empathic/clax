//! An invite the owner makes under a `[serve] trusted_hosts` name (a front
//! on this machine that keeps its name and ends TLS, such as `tailscale
//! serve`) names that host over `https`, on a daemon that listens on
//! loopback only: a machine that reaches the name connects through it.
use clax_testkit::TestServer;
use serde_json::{Value, json};

/// The `tailscale serve` name these tests trust.
const TRUSTED: &str = "box.example.ts.net";

/// The tailnet login the daemon's `[serve] owner_tailscale_login` names.
const OWNER: &str = "owner@example";

/// A loopback daemon trusting [`TRUSTED`], naming tailnet viewers, whose
/// owner on the tailnet is [`OWNER`].
async fn fronted() -> TestServer {
    TestServer::spawn_with(|s| {
        s.trusted_hosts = vec![TRUSTED.to_string()].into();
        s.tailscale_identity = true;
        s.owner_tailscale_login = Some(std::sync::Arc::from(OWNER));
    })
    .await
}

/// `POST /api/people/invites {name: "Sam"}` through [`TRUSTED`] as the
/// tailnet user `login`, from the shell's own origin: its status and body.
async fn invite_as(ts: &TestServer, login: &str) -> (u16, Value) {
    let res = ts
        .client
        .post(format!("{}/api/people/invites", ts.base))
        .header("host", TRUSTED)
        .header("origin", format!("https://{TRUSTED}"))
        .header("tailscale-user-login", login)
        .header("tailscale-user-name", "Someone")
        .header("sec-fetch-site", "same-origin")
        .json(&json!({"name": "Sam"}))
        .send()
        .await
        .unwrap();
    let status = res.status().as_u16();
    (status, res.json().await.unwrap_or(Value::Null))
}

#[tokio::test]
async fn an_invite_made_under_a_trusted_host_names_it_over_https() {
    let ts = fronted().await;
    let (status, body) = invite_as(&ts, OWNER).await;
    assert_eq!(status, 201, "{body}");
    let command = body["invite"]["command"].as_str().unwrap();
    let url = command.strip_prefix("clax connect ").expect(command);
    assert!(
        url.starts_with(&format!("https://{TRUSTED}/i/")),
        "{command}"
    );
    assert_eq!(body["invite"]["encrypted"], true, "{body}");
    // It is an address `clax connect` takes.
    let parsed = clax_core::remote::DaemonUrl::parse(url).unwrap();
    assert_eq!(parsed.base, format!("https://{TRUSTED}"));
    assert_eq!(parsed.host, TRUSTED);
    assert!(parsed.invite.is_some(), "{url}");
    assert_eq!(ts.store.list_invites().unwrap().len(), 1);
}

#[tokio::test]
async fn another_tailnet_user_under_the_trusted_host_makes_no_invite() {
    let ts = fronted().await;
    let (status, body) = invite_as(&ts, "sam@example").await;
    assert_ne!(status, 201, "{body}");
    assert!(
        ts.store.list_invites().unwrap().is_empty(),
        "no invite is made: {body}"
    );
}
