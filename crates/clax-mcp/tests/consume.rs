//! `clax_mcp::consume` with a stand-in `clax queue consume`: what a start
//! runs, `wait`, and how each claim reaches the session under Codex and
//! opencode.

use clax_core::wake::shell_quote;
use clax_mcp::consume::{Ask, Consumers, Start, Tell, claim_notice};
use clax_testkit::{until, within};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

fn script(path: &Path, body: &str) -> PathBuf {
    clax_fake_exe::install(path, &format!("#!/bin/sh\n{body}\n"))
}

/// A stand-in `clax` in `dir`: it writes its arguments to `dir/args`,
/// prints the `consuming` line, then each line written to the FIFO
/// `dir/out`, and exits 130 once its stdin closes.
struct Fake {
    dir: tempfile::TempDir,
    out: Option<std::fs::File>,
}

impl Fake {
    fn new() -> Fake {
        let dir = tempfile::tempdir().unwrap();
        let made = std::process::Command::new("mkfifo")
            .arg(dir.path().join("out"))
            .status()
            .unwrap();
        assert!(made.success());
        script(
            &dir.path().join("clax"),
            r#"d="$(dirname "$0")"
printf '%s\n' "$@" > "$d/args"
echo '{"event":"consuming","queue":"Q","consumer":{"id":"K","name":"ci"},"parallel":1}'
cat "$d/out" &
reader=$!
cat > /dev/null
kill "$reader" 2>/dev/null
exit 130"#,
        );
        Fake { dir, out: None }
    }

    fn consumers(&self) -> Consumers {
        std::fs::create_dir_all(self.dir.path().join("home")).unwrap();
        Consumers::new(
            self.dir.path().join("clax"),
            self.dir.path().join("home"),
            7480,
        )
    }

    /// Has the stand-in print `line`.
    fn say(&mut self, line: &str) {
        use std::io::Write as _;
        let out = self.out.get_or_insert_with(|| {
            std::fs::OpenOptions::new()
                .write(true)
                .open(self.dir.path().join("out"))
                .unwrap()
        });
        writeln!(out, "{line}").unwrap();
        out.flush().unwrap();
    }

    fn claim(&mut self, report: &str) {
        let dir = self.dir.path().join(format!("r-{report}"));
        std::fs::create_dir_all(&dir).unwrap();
        self.say(
            &json!({"event": "claimed", "report": report, "url": format!("http://x/{report}"),
                "title": "Total", "dir": dir, "instructions": dir.join("instructions.md")})
            .to_string(),
        );
    }
}

fn ask(start: Start, tell: Tell) -> Ask {
    Ask {
        start,
        tell,
        release: None,
        stop: false,
        wait: false,
        wait_within: None,
    }
}

fn stop() -> Ask {
    Ask {
        stop: true,
        ..ask(Start::default(), Tell::Nothing(String::new()))
    }
}

fn waiting(within: Option<Duration>) -> Ask {
    Ask {
        wait: true,
        wait_within: within,
        ..ask(Start::default(), Tell::Wait)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_names_the_remote_and_the_consumer() {
    let f = Fake::new();
    let consumers = f.consumers();
    let start = Start {
        remote: Some("acme".into()),
        consumer: Some("ci".into()),
        parallel: Some(2),
    };
    let v = consumers
        .call("S", "Q", ask(start, Tell::Nothing("n".into())))
        .await
        .unwrap();
    assert_eq!(v["running"], true, "{v}");
    let args = std::fs::read_to_string(f.dir.path().join("args")).unwrap();
    assert_eq!(
        args.lines().collect::<Vec<_>>(),
        [
            "--json",
            "--port",
            "7480",
            "queue",
            "consume",
            "Q",
            "--parallel",
            "2",
            "--stop-on-eof",
            "--limit",
            "60",
            "--remote",
            "acme",
            "--as=ci"
        ]
    );
    let stopped = consumers.call("S", "Q", stop()).await.unwrap();
    assert_eq!(stopped["running"], false, "{stopped}");
}

/// A wait returns when a report is claimed; a second one while it is
/// open returns at once, saying so; a bounded one with nothing new
/// returns the status as it was.
#[tokio::test(flavor = "multi_thread")]
async fn a_wait_returns_once_a_report_is_claimed_and_only_one_is_open() {
    let mut f = Fake::new();
    let consumers = f.consumers();
    let started = consumers
        .call("S", "Q", ask(Start::default(), Tell::Wait))
        .await
        .unwrap();
    assert_eq!(started["wake"]["via"], "wait", "{started}");
    let unchanged = consumers
        .call("S", "Q", waiting(Some(Duration::ZERO)))
        .await
        .unwrap();
    assert_eq!(unchanged["held"], json!([]), "{unchanged}");

    let one = tokio::spawn({
        let c = consumers.clone();
        async move { c.call("S", "Q", waiting(None)).await.unwrap() }
    });
    let two = tokio::spawn({
        let c = consumers.clone();
        async move { c.call("S", "Q", waiting(None)).await.unwrap() }
    });
    // Whichever came second is answered at once.
    let (first, other) = answered_first(one, two).await;
    assert_eq!(first["already_waiting"], true, "{first}");
    f.claim("A");
    let woken = within("the wait woken by the claim", other).await.unwrap();
    assert_eq!(woken["held"][0]["report"], "A", "{woken}");
    assert!(woken.get("already_waiting").is_none(), "{woken}");
    consumers.call("S", "Q", stop()).await.unwrap();
}

/// Of two waits, the one answered first and the other.
async fn answered_first(
    one: tokio::task::JoinHandle<Value>,
    two: tokio::task::JoinHandle<Value>,
) -> (Value, tokio::task::JoinHandle<Value>) {
    until("one of two waits answered", || async {
        (one.is_finished() || two.is_finished()).then_some(())
    })
    .await;
    if one.is_finished() {
        (one.await.unwrap(), two)
    } else {
        (two.await.unwrap(), one)
    }
}

/// A stop while a wait is open ends the wait, which says nothing runs.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_ends_an_open_wait() {
    let f = Fake::new();
    let consumers = f.consumers();
    consumers
        .call("S", "Q", ask(Start::default(), Tell::Wait))
        .await
        .unwrap();
    let spawn_wait = || {
        let c = consumers.clone();
        tokio::spawn(async move { c.call("S", "Q", waiting(None)).await.unwrap() })
    };
    // The one not answered at once is open.
    let (first, open) = answered_first(spawn_wait(), spawn_wait()).await;
    assert_eq!(first["already_waiting"], true, "{first}");
    // The wait holds no lock: the stop goes on.
    let stopped = consumers.call("S", "Q", stop()).await.unwrap();
    assert_eq!(stopped["running"], false, "{stopped}");
    let ended = within("the wait ended by the stop", open).await.unwrap();
    assert_eq!(ended["running"], false, "{ended}");
}

/// Under Codex each claim's notice goes to `codex queue`; one that fails
/// turns the status's `wake` to polling, with why.
#[tokio::test(flavor = "multi_thread")]
async fn each_claim_is_pushed_to_codex_and_a_failed_push_is_said() {
    let mut f = Fake::new();
    let got = f.dir.path().join("codex-args");
    let codex = script(
        &f.dir.path().join("codex"),
        &format!(
            "printf '%s|' \"$@\" \"$CODEX_HOME\" > {}.tmp && mv {0}.tmp {0}\n[ -e {0}.fail ] && exit 3\nexit 0",
            shell_quote(&got.to_string_lossy())
        ),
    );
    let tell = Tell::Codex {
        bin: codex,
        thread: "th-1".into(),
        home: Some("/cx".into()),
    };
    let consumers = f.consumers();
    let v = consumers
        .call("S", "Q", ask(Start::default(), tell))
        .await
        .unwrap();
    assert_eq!(v["wake"]["via"], "queue", "{v}");
    f.claim("A");
    let args = until("codex queue run", || async {
        std::fs::read_to_string(&got).ok()
    })
    .await;
    let dir = f.dir.path().join("r-A");
    let notice = claim_notice(
        "Q",
        "ci",
        &json!({"report": "A", "url": "http://x/A", "title": "Total",
            "dir": dir, "instructions": dir.join("instructions.md")}),
    );
    assert_eq!(args, format!("queue|--thread|th-1|--message|{notice}|/cx|"));

    std::fs::write(f.dir.path().join("codex-args.fail"), "").unwrap();
    f.claim("B");
    let v = until("the failed push said", || async {
        let v = consumers
            .call(
                "S",
                "Q",
                ask(Start::default(), Tell::Nothing(String::new())),
            )
            .await
            .unwrap();
        (v["wake"]["when_idle"] == false).then_some(v)
    })
    .await;
    assert!(
        v["wake"]["reason"]
            .as_str()
            .unwrap()
            .starts_with("codex queue failed"),
        "{v}"
    );
    consumers.call("S", "Q", stop()).await.unwrap();
}

/// A claim an open wait returns is not also pushed; one that no wait
/// returns is.
#[tokio::test(flavor = "multi_thread")]
async fn a_claim_an_open_wait_returns_is_not_pushed_as_well() {
    let mut f = Fake::new();
    let file = f.dir.path().join("notices.txt");
    let consumers = f.consumers();
    consumers
        .call("S", "Q", ask(Start::default(), Tell::Plugin(file.clone())))
        .await
        .unwrap();
    let one = tokio::spawn({
        let c = consumers.clone();
        async move { c.call("S", "Q", waiting(None)).await.unwrap() }
    });
    let two = tokio::spawn({
        let c = consumers.clone();
        async move { c.call("S", "Q", waiting(None)).await.unwrap() }
    });
    // The second is answered at once: the first is open.
    let (_, open) = answered_first(one, two).await;
    f.claim("A");
    let woken = within("the wait woken by the claim", open).await.unwrap();
    assert_eq!(woken["held"][0]["report"], "A", "{woken}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "");
    f.claim("B");
    let text = until("B's notice written", || async {
        std::fs::read_to_string(&file)
            .ok()
            .filter(|t| !t.is_empty())
    })
    .await;
    assert!(
        text.contains("claimed report B") && !text.contains("claimed report A"),
        "{text}"
    );
    consumers.call("S", "Q", stop()).await.unwrap();
}

/// Under opencode each claim's notice is a line of the plugin's file,
/// which a start empties.
#[tokio::test(flavor = "multi_thread")]
async fn each_claim_is_a_line_of_the_plugins_file() {
    let mut f = Fake::new();
    let file = f.dir.path().join("notices.txt");
    std::fs::write(&file, "an earlier run's\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let consumers = f.consumers();
    let v = consumers
        .call("S", "Q", ask(Start::default(), Tell::Plugin(file.clone())))
        .await
        .unwrap();
    assert_eq!(v["wake"]["via"], "plugin", "{v}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "");
    f.claim("A");
    let text = until("the notice written", || async {
        std::fs::read_to_string(&file)
            .ok()
            .filter(|t| !t.is_empty())
    })
    .await;
    assert!(
        text.starts_with("[clax] Consumer \"ci\" claimed report A in queue Q: \"Total\"")
            && text.ends_with("held.\n")
            && text.lines().count() == 1,
        "{text}"
    );
    consumers.call("S", "Q", stop()).await.unwrap();
}
