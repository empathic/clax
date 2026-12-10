//! `clax pack eval` against a daemon in a scratch home whose ClaxBot is a
//! scripted model (`clax_testkit::fake_messages`): the board pack of Pack
//! API 1.1 with one eval at two tiers, published and approved; what the
//! command says before it starts, each trial as it ends, the cases' lines,
//! `--json`, and the exit status.
use crate::common::Env;
use assert_cmd::Command;
use clax_testkit::fake_messages::{FakeMessages, Turn};
use clax_testkit::packs::{board_evals_files, groom_eval};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::process::Stdio;

const KEY_ENV: &str = "CLAX_TEST_PACK_EVAL_KEY";
const KEY: &str = "sk-ant-api03-PACKEVALCLITESTKEY-abcd";

const MOVE_BOTH: &str = "const a = await clax.board.move(\"c1\", \"Done\");\n\
    const b = await clax.board.move(\"c3\", \"Done\");\n\
    return [a.column, b.column];";

fn moved() -> Value {
    json!({"summary": "Moved the two done cards.", "moved": ["c1", "c3"]})
}

fn nothing() -> Value {
    json!({"summary": "Nothing to do.", "moved": []})
}

/// A daemon in a scratch home whose ClaxBot answers from `fake`, holding
/// the board clax with its groomer's eval at `quick` and `default`, one
/// trial each, approved; stopped when the home is dropped.
struct Daemon {
    env: Env,
    aid: String,
}

impl Daemon {
    fn clax(&self) -> Command {
        let mut c = self.env.cmd();
        c.env(KEY_ENV, KEY)
            .env("CLAX_NO_OPEN", "1")
            .env("RUST_LOG", "error");
        c
    }

    fn start(fake: &FakeMessages) -> Daemon {
        let mut d = Daemon {
            env: Env::new(),
            aid: String::new(),
        };
        let home = d.home();
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(
            home.join("config.toml"),
            format!(
                "[bot]\nbase_url = \"{}\"\napi_key_env = \"{KEY_ENV}\"\n",
                fake.base
            ),
        )
        .unwrap();
        // The daemon outlives the command: its output goes nowhere, so no
        // pipe is held open on it.
        let mut serve = std::process::Command::new(crate::common::clax());
        serve
            .env("CLAX_HOME", &home)
            .env("HOME", d.env.dir.path())
            .env("CLAX_CODEX_BIN", "")
            .env("CLAX_NO_OPEN", "1")
            .env("RUST_LOG", "error")
            .env(KEY_ENV, KEY);
        for var in [
            "CLAX_CHANNEL",
            "CLAUDECODE",
            "CODEX_THREAD_ID",
            "PI_CODING_AGENT",
        ] {
            serve.env_remove(var);
        }
        let st = serve
            .args(["--port", "0", "serve"])
            .stdout(Stdio::null())
            .status()
            .unwrap();
        assert!(st.success());
        let mut files = board_evals_files(&[("groom", &groom_eval(1, &["quick", "default"]))]);
        files["index.html"] = json!({"content": "<p>board</p>"});
        let v = d.send(
            reqwest::Method::POST,
            "/api/artifacts",
            json!({"title": "Board", "files": files}),
        );
        d.aid = v["artifact"]["id"].as_str().unwrap().to_string();
        let packs = d.send(
            reqwest::Method::GET,
            &format!("/api/artifacts/{}/pack-approvals", d.aid),
            Value::Null,
        );
        let hash = packs["packs"][0]["hash"].as_str().unwrap().to_string();
        d.send(
            reqwest::Method::PUT,
            &format!("/api/artifacts/{}/pack-approvals/board", d.aid),
            json!({"version": 1, "hash": hash}),
        );
        d
    }

    fn home(&self) -> PathBuf {
        self.env.dir.path().join("ax")
    }

    fn info(&self) -> Value {
        serde_json::from_slice(&std::fs::read(self.home().join("daemon.json")).unwrap()).unwrap()
    }

    /// A request as the owner, by the daemon's token: its JSON.
    fn send(&self, m: reqwest::Method, path: &str, body: Value) -> Value {
        let info = self.info();
        let http = reqwest::blocking::Client::builder()
            .no_proxy()
            .build()
            .unwrap();
        let r = http
            .request(m, format!("http://127.0.0.1:{}{path}", info["port"]))
            .bearer_auth(info["token"].as_str().unwrap());
        let r = if body.is_null() { r } else { r.json(&body) };
        let res = r.send().unwrap();
        let status = res.status();
        let v: Value = res.json().unwrap();
        assert!(status.is_success(), "{path}: {status} {v}");
        v
    }

    fn eval(&self) -> Command {
        let mut c = self.clax();
        c.args(["pack", "eval", &self.aid, "board"]);
        c
    }
}

#[test]
fn an_eval_says_what_it_spends_each_trial_and_the_cheapest_passing_tier() {
    // The trials of an eval run in its lane in the order made: the
    // `quick` trial finishes at once, the `default` one moves both done
    // cards and finishes. Then `--json` at `default`, then `quick` alone.
    let fake = FakeMessages::start_on_thread(vec![
        Turn::finish_with(nothing()),
        Turn::script("tu_1", "Move", MOVE_BOTH),
        Turn::finish_with(moved()),
        Turn::script("tu_2", "Move", MOVE_BOTH),
        Turn::finish_with(moved()),
        Turn::finish_with(nothing()),
    ]);
    let d = Daemon::start(&fake);
    // Not confirmed: nothing starts.
    let out = d.eval().write_stdin("n\n").output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(text.contains("2 runs, at most "), "{text}");
    assert!(text.contains("not started"), "{text}");
    // Confirmed by flag: the plan, a line a trial, the case, the counts.
    let out = d.eval().arg("--yes").output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{text}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let lines: Vec<&str> = text.lines().collect();
    assert!(lines[0].starts_with("board@sha256:"), "{text}");
    assert!(
        lines[0].ends_with(", 1 case, tiers quick default"),
        "{text}"
    );
    assert!(lines[1].starts_with("2 runs, at most "), "{text}");
    assert!(lines.contains(&"groom quick trial 1: FAIL"), "{text}");
    assert!(lines.contains(&"groom default trial 1: ok"), "{text}");
    assert!(
        lines.contains(&"groom  quick 0/1 FAIL   default 1/1 ok   cheapest passing: default"),
        "{text}"
    );
    assert!(
        text.contains("  quick trial 1: expect.result: a result matching "),
        "{text}"
    );
    assert!(
        lines
            .last()
            .unwrap()
            .starts_with("1 of 1 evals pass at some tier; "),
        "{text}"
    );
    // --json, at `default` alone.
    let out = d
        .eval()
        .args(["--yes", "--json", "--tier", "default"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["status"], "ended");
    assert_eq!(v["cases"][0]["name"], "groom");
    assert_eq!(v["cases"][0]["cheapest"], "default");
    assert_eq!(
        v["cases"][0]["tiers"],
        json!([{"tier": "default", "trials": 1, "passed": 1, "failed": 0,
                "inconclusive": 0, "status": "passed", "failures": []}])
    );
    // No tier passes: exit 1.
    let out = d
        .eval()
        .args(["--yes", "--tier", "quick"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(
        text.contains("groom  quick 0/1 FAIL   passes at no tier"),
        "{text}"
    );
    assert!(text.contains("0 of 1 evals pass at some tier"), "{text}");
    // --json asks nothing.
    let out = d.eval().arg("--json").output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(fake.left(), 0);
}
