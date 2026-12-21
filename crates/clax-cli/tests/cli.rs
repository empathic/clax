use assert_cmd::Command;
use clax_core::audit::AuditCtx;
use predicates::prelude::*;

use crate::common::Env;

#[test]
fn status_without_daemon_reports_not_running() {
    let e = Env::new();
    e.cmd()
        .args(["status", "--json"])
        .assert()
        .success()
        .stdout(predicate::str::contains("\"running\":false"));
}

#[test]
fn serve_starts_a_background_daemon_and_stop_ends_it() {
    let e = Env::new();
    let out = e
        .cmd()
        .args(["serve", "--json", "--port", "0"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["running"], true);
    let port = v["port"].as_u64().unwrap();
    assert!(port > 0);
    let again: serde_json::Value = serde_json::from_slice(
        &e.cmd()
            .args(["serve", "--json", "--port", "0"])
            .assert()
            .success()
            .get_output()
            .stdout,
    )
    .unwrap();
    assert_eq!(
        again["port"].as_u64().unwrap(),
        port,
        "second serve reuses the running daemon"
    );
    let st: serde_json::Value = serde_json::from_slice(
        &e.cmd()
            .args(["status", "--json"])
            .assert()
            .success()
            .get_output()
            .stdout,
    )
    .unwrap();
    assert_eq!(st["running"], true);
    assert!(st["url"].as_str().unwrap().starts_with("http://localhost:"));
    e.stop();
    let st: serde_json::Value = serde_json::from_slice(
        &e.cmd()
            .args(["status", "--json"])
            .assert()
            .success()
            .get_output()
            .stdout,
    )
    .unwrap();
    assert_eq!(st["running"], false);
}

#[test]
fn serve_with_a_different_bind_than_the_running_daemon_fails() {
    let e = Env::new();
    e.cmd().args(["serve", "--port", "0"]).assert().success();
    e.cmd()
        .args(["serve", "--port", "0", "--bind", "0.0.0.0"])
        .assert()
        .failure()
        .code(1)
        .stderr(predicate::str::contains("clax stop"));
    e.stop();
}

#[test]
fn concurrent_auto_starts_yield_one_daemon() {
    let e = Env::new();
    let handles: Vec<_> = (0..4)
        .map(|_| {
            let home = e.dir.path().join("ax");
            let hd = e.dir.path().to_path_buf();
            std::thread::spawn(move || {
                let mut c = Command::new(crate::common::clax());
                c.env("CLAX_HOME", home)
                    .env("CLAX_CODEX_BIN", "")
                    .env("HOME", hd)
                    .args(["status", "--start", "--json", "--port", "0"]);
                let out = c.assert().success().get_output().stdout.clone();
                serde_json::from_slice::<serde_json::Value>(&out).unwrap()["pid"]
                    .as_u64()
                    .unwrap()
            })
        })
        .collect();
    let pids: std::collections::HashSet<u64> =
        handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(pids.len(), 1, "all callers found the same daemon");
    e.stop();
}
fn write(dir: &std::path::Path, name: &str, content: &str) -> std::path::PathBuf {
    let p = dir.join(name);
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(&p, content).unwrap();
    p
}

/// `clax <args> --json`, asserted to succeed: its JSON.
fn json_of(e: &Env, args: &[&str]) -> serde_json::Value {
    let out = e
        .cmd()
        .args(args)
        .arg("--json")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    serde_json::from_slice(&out).unwrap()
}

#[test]
fn tags_are_made_applied_listed_and_deleted_from_the_command_line() {
    let e = Env::new();
    let index = write(e.dir.path(), "index.html", "<title>Plan</title><p>p</p>");
    // No tags yet: a publish naming one publishes nothing.
    e.cmd()
        .args([
            "publish",
            "--contract",
            "clax@1.0",
            "--port",
            "0",
            "--tags",
            "design",
        ])
        .arg(&index)
        .assert()
        .failure()
        .stderr(predicate::str::contains("no tags yet"));
    assert_eq!(json_of(&e, &["list"])["artifacts"], serde_json::json!([]));
    let made = json_of(
        &e,
        &[
            "tags",
            "create",
            "design",
            "--colour",
            "blue",
            "--description",
            "Waiting on a design pass",
        ],
    );
    assert_eq!(made["tag"]["colour"], "blue");
    json_of(&e, &["tags", "create", "draft"]);
    e.cmd()
        .args(["tags", "create", "DESIGN"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("tag_exists"));
    // Publish with tags, then change them.
    let out = e
        .cmd()
        .args([
            "publish",
            "--contract",
            "clax@1.0",
            "--tags",
            "Design,draft",
        ])
        .arg(&index)
        .assert()
        .success()
        .stdout(predicate::str::contains("tags: design, draft"))
        .get_output()
        .stdout
        .clone();
    let url = String::from_utf8(out).unwrap();
    let id = url
        .split("/a/")
        .nth(1)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .to_string();
    let other = write(e.dir.path(), "other.html", "<title>Other</title>");
    e.cmd()
        .args(["publish", "--contract", "clax@1.0"])
        .arg(&other)
        .assert()
        .success();
    let t = json_of(&e, &["tag", &id, "--remove", "draft"]);
    assert_eq!(t["tags"][0]["name"], "design");
    assert_eq!(t["tags"].as_array().unwrap().len(), 1);
    e.cmd()
        .args(["tag", &id, "--add", "urgent"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("design, draft"));
    // List and filter.
    let only = json_of(&e, &["list", "--tag", "design"]);
    let ids: Vec<&str> = only["artifacts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec![id.as_str()]);
    e.cmd()
        .args(["list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Plan  [design]"));
    let tags = json_of(&e, &["tags"]);
    assert_eq!(tags["tags"][0]["name"], "design");
    assert_eq!(tags["tags"][0]["count"], 1);
    // Edit by name, then delete: the artifact loses it.
    let edited = json_of(&e, &["tags", "edit", "design", "--name", "Design review"]);
    assert_eq!(edited["tag"]["name"], "Design review");
    let gone = json_of(&e, &["tags", "delete", "design review"]);
    assert_eq!(gone["artifacts"], 1);
    let after = json_of(&e, &["list", "--tag", "Design review"]);
    assert_eq!(after["artifacts"], serde_json::json!([]));
    e.cmd()
        .args(["tags", "delete", "nope"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("no tag is named 'nope'"));
    e.stop();
}

#[test]
fn a_publish_whose_tags_are_refused_publishes_and_exits_non_zero() {
    let e = Env::new();
    let index = write(e.dir.path(), "index.html", "<title>Full</title><p>1</p>");
    let max = clax_core::tags::MAX_ARTIFACT_TAGS;
    let out = e
        .cmd()
        .args(["publish", "--contract", "clax@1.0", "--json", "--port", "0"])
        .arg(&index)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let id = serde_json::from_slice::<serde_json::Value>(&out).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let names: Vec<String> = (0..=max).map(|i| format!("t{i}")).collect();
    for n in &names {
        e.cmd().args(["tags", "create", n]).assert().success();
    }
    let mut add = vec!["tag".to_string(), id.clone()];
    for n in &names[..max] {
        add.extend(["--add".to_string(), n.clone()]);
    }
    e.cmd().args(&add).assert().success();
    // One more is past the bound: the version lands, then the command fails
    // saying the tags were not applied.
    write(e.dir.path(), "index.html", "<title>Full</title><p>2</p>");
    e.cmd()
        .args(["publish", "--id", &id, "--tags", &names[max]])
        .arg(&index)
        .assert()
        .failure()
        .stdout(predicate::str::contains("published v2"))
        .stderr(predicate::str::contains(
            "published, but the tags were not applied",
        ));
    let list = json_of(&e, &["list"]);
    assert_eq!(list["artifacts"][0]["current_version"], 2);
    assert_eq!(list["artifacts"][0]["tags"].as_array().unwrap().len(), max);
    e.stop();
}

#[test]
fn publish_list_pin_open_delete_roundtrip() {
    let e = Env::new();
    let index = write(
        e.dir.path(),
        "site/index.html",
        "<title>Hello</title><p>v1</p>",
    );
    write(e.dir.path(), "site/app.js", "1");
    write(e.dir.path(), "site/img/logo.png", "not-really-png");
    let out = e
        .cmd()
        .args([
            "publish",
            "--contract",
            "clax@1.0",
            "--json",
            "--port",
            "0",
            "--title",
            "Hello",
            "--dir",
        ])
        .arg(e.dir.path().join("site"))
        .arg(&index)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    let id = v["id"].as_str().unwrap().to_string();
    assert_eq!(v["version"], 1);
    assert!(v["url"].as_str().unwrap().ends_with(&format!("/a/{id}")));

    let list: serde_json::Value = serde_json::from_slice(
        &e.cmd()
            .args(["list", "--json"])
            .assert()
            .success()
            .get_output()
            .stdout,
    )
    .unwrap();
    assert_eq!(list["artifacts"][0]["title"], "Hello");
    let files: serde_json::Value = serde_json::from_slice(
        &e.cmd()
            .args(["list", "--json", "--files", &id])
            .assert()
            .success()
            .get_output()
            .stdout,
    )
    .unwrap();
    assert!(files["files"]["img/logo.png"].is_object());

    write(e.dir.path(), "site/index.html", "<p>v2</p>");
    let v2: serde_json::Value = serde_json::from_slice(
        &e.cmd()
            .args(["publish", "--json", "--id", &id])
            .arg(&index)
            .assert()
            .success()
            .get_output()
            .stdout,
    )
    .unwrap();
    assert_eq!(v2["version"], 2);

    e.cmd().args(["pin", &id]).assert().success();
    let list: serde_json::Value = serde_json::from_slice(
        &e.cmd()
            .args(["list", "--json"])
            .assert()
            .success()
            .get_output()
            .stdout,
    )
    .unwrap();
    assert_eq!(list["artifacts"][0]["pinned"], true);
    e.cmd().args(["unpin", &id]).assert().success();

    let open: serde_json::Value = serde_json::from_slice(
        &e.cmd()
            .args(["open", "--json", &id])
            .assert()
            .success()
            .get_output()
            .stdout,
    )
    .unwrap();
    assert!(open["url"].as_str().unwrap().contains(&format!("/a/{id}")));
    let open2: serde_json::Value = serde_json::from_slice(
        &e.cmd()
            .args(["open", "--json", open["url"].as_str().unwrap()])
            .assert()
            .success()
            .get_output()
            .stdout,
    )
    .unwrap();
    assert_eq!(open, open2, "open accepts a URL too");

    e.cmd().args(["delete", &id]).assert().success();
    e.cmd()
        .args(["list", "--json"])
        .assert()
        .success()
        .stdout(predicate::str::contains(&id).not());
    e.cmd()
        .args(["delete", &id])
        .assert()
        .failure()
        .stderr(predicate::str::contains("not_found"));
    e.stop();
}

#[test]
fn publish_rejects_missing_index_and_bad_id() {
    let e = Env::new();
    e.cmd()
        .args(["publish", "--contract", "clax@1.0", "--port", "0"])
        .arg(e.dir.path().join("nope.html"))
        .assert()
        .failure()
        .stderr(predicate::str::contains("nope.html"));
    e.cmd()
        .args(["open", "not-an-id"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("invalid_id"));
    e.stop();
}

#[test]
fn doctor_runs_all_checks() {
    let e = Env::new();
    e.cmd().args(["serve", "--port", "0"]).assert().success();
    let out = e
        .cmd()
        .args(["doctor", "--json"])
        .assert()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    let names: Vec<&str> = v["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    let version: serde_json::Value =
        serde_json::from_slice(&e.cmd().args(["version", "--json"]).output().unwrap().stdout)
            .unwrap();
    let commit = version["commit"].as_str().unwrap();
    let build = v["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "build")
        .expect("a build check");
    assert!(
        build["detail"].as_str().unwrap().ends_with(commit),
        "{build}"
    );
    // The daemon names the commit it was built from.
    let status: serde_json::Value =
        serde_json::from_slice(&e.cmd().args(["status", "--json"]).output().unwrap().stdout)
            .unwrap();
    assert_eq!(status["commit"], commit, "{status}");
    let text = String::from_utf8(e.cmd().arg("status").output().unwrap().stdout).unwrap();
    assert!(text.contains(&format!("commit {}", &commit[..7])), "{text}");
    for n in [
        "build",
        "home",
        "config",
        "daemon",
        "daemon_json_mode",
        "db_integrity",
        "corrupt_rows",
        "version_files",
        "stale_files",
        "assets",
        "ui",
    ] {
        assert!(names.contains(&n), "{n}");
    }
    let ui = v["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "ui")
        .unwrap();
    assert_eq!(ui["ok"], true, "{ui}");
    e.stop();
}

#[test]
fn publish_dir_skips_dotfiles_and_mirrors_on_update() {
    let e = Env::new();
    let index = write(
        e.dir.path(),
        "site/index.html",
        "<title>Site</title><p>v1</p>",
    );
    write(e.dir.path(), "site/a.js", "1");
    write(e.dir.path(), "site/.hidden", "secret");
    let site = e.dir.path().join("site");
    let out = e
        .cmd()
        .args([
            "publish",
            "--contract",
            "clax@1.0",
            "--json",
            "--port",
            "0",
            "--dir",
        ])
        .arg(&site)
        .arg(&index)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let id = serde_json::from_slice::<serde_json::Value>(&out).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let files = |e: &Env| -> serde_json::Value {
        serde_json::from_slice(
            &e.cmd()
                .args(["list", "--json", "--files", &id])
                .assert()
                .success()
                .get_output()
                .stdout,
        )
        .unwrap()
    };
    let f = files(&e);
    assert!(f["files"]["a.js"].is_object());
    assert!(f["files"][".hidden"].is_null());

    std::fs::remove_file(site.join("a.js")).unwrap();
    e.cmd()
        .args(["publish", "--json", "--id", &id, "--dir"])
        .arg(&site)
        .arg(&index)
        .assert()
        .success();
    let f = files(&e);
    assert!(f["files"]["a.js"].is_null());
    assert!(
        f["files"]["clax.json"].is_object(),
        "the declaration is carried, not mirrored away"
    );
    e.stop();
}

#[test]
fn missing_clax_home_and_home_is_an_error() {
    Command::new(crate::common::clax())
        .env_remove("CLAX_HOME")
        .env_remove("HOME")
        .args(["status", "--json"])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "neither CLAX_HOME nor HOME is set",
        ));
}

#[test]
fn doctor_names_corrupt_rows_and_still_checks_good_artifacts() {
    let e = Env::new();
    let home = clax_core::Home::at(e.dir.path().join("ax"));
    let store = clax_store::Store::open(&home).unwrap();
    let make = |title: &str| {
        let p = clax_core::publish::validate(
            serde_json::from_value(serde_json::json!({"contract": "clax@1.0",
                "title": title,
                "files": {"index.html": {"content": "<p>", "encoding": "utf8"}}
            }))
            .unwrap(),
        )
        .unwrap();
        store
            .create_artifact(&AuditCtx::DAEMON, p, None)
            .unwrap()
            .0
            .id
    };
    let good = make("good");
    let bad = make("bad");
    drop(store);
    rusqlite::Connection::open(home.db_path())
        .unwrap()
        .execute(
            "UPDATE artifacts SET capabilities_json = 'nope' WHERE id = ?1",
            [&bad],
        )
        .unwrap();
    // Remove a file of the good artifact so version_files has something to find.
    std::fs::remove_file(
        home.version_dir(&clax_core::ArtifactId::parse(&good).unwrap(), 1)
            .join("index.html"),
    )
    .unwrap();

    let out = e.cmd().args(["doctor", "--json"]).output().unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let check = |name: &str| {
        v["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == name)
            .unwrap_or_else(|| panic!("no {name} check"))
            .clone()
    };
    let corrupt = check("corrupt_rows");
    assert_eq!(corrupt["ok"], false);
    assert_eq!(corrupt["detail"], format!("{bad}:capabilities_json"));
    let files = check("version_files");
    assert_eq!(files["ok"], false);
    assert_eq!(files["detail"], format!("missing {good}:index.html"));
}

fn make_artifact(store: &clax_store::Store, title: &str) -> clax_core::ArtifactId {
    let p = clax_core::publish::validate(
        serde_json::from_value(serde_json::json!({"contract": "clax@1.0",
            "title": title,
            "files": {"index.html": {"content": "<p>", "encoding": "utf8"}}
        }))
        .unwrap(),
    )
    .unwrap();
    clax_core::ArtifactId::parse(
        &store
            .create_artifact(&AuditCtx::DAEMON, p, None)
            .unwrap()
            .0
            .id,
    )
    .unwrap()
}

fn doctor_check(e: &Env, args: &[&str], name: &str) -> serde_json::Value {
    let out = e
        .cmd()
        .arg("doctor")
        .args(args)
        .arg("--json")
        // `--agent` runs every clax on PATH.
        .env(
            "PATH",
            crate::common::system_path_without(e.dir.path(), &["clax"]),
        )
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    v["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == name)
        .unwrap_or_else(|| panic!("no {name} check"))
        .clone()
}

#[test]
fn doctor_fix_clears_stale_files() {
    let e = Env::new();
    let home = clax_core::Home::at(e.dir.path().join("ax"));
    let store = clax_store::Store::open(&home).unwrap();
    let id = make_artifact(&store, "A");
    drop(store);
    let versions = home.artifact_dir(&id).join("versions");
    std::fs::create_dir_all(versions.join(".tmp-x")).unwrap();
    std::fs::create_dir_all(versions.join("99")).unwrap();
    rusqlite::Connection::open(home.db_path())
        .unwrap()
        .execute(
            "INSERT INTO artifacts (id, title, created_at, updated_at, current_version, contract_version)
             VALUES ('zzzzzzzzzzzz', 'z', 'x', 'x', 0, '1')",
            [],
        )
        .unwrap();

    let before = doctor_check(&e, &[], "stale_files");
    assert_eq!(before["ok"], false);
    let detail = before["detail"].as_str().unwrap();
    assert!(detail.contains(".tmp-x"), "{detail}");
    assert!(detail.contains("versions/99"), "{detail}");
    assert!(detail.contains("zzzzzzzzzzzz"), "{detail}");

    let fixed = doctor_check(&e, &["--fix"], "stale_files");
    assert_eq!(fixed["ok"], true, "{fixed}");
    assert!(!versions.join(".tmp-x").exists());
    assert!(!versions.join("99").exists());
    assert!(versions.join("1").exists(), "live version is kept");
    assert_eq!(doctor_check(&e, &[], "stale_files")["ok"], true);
}

#[test]
fn doctor_fix_clears_asset_problems() {
    let e = Env::new();
    let home = clax_core::Home::at(e.dir.path().join("ax"));
    let store = clax_store::Store::open(&home).unwrap();
    let live = make_artifact(&store, "live");
    let gone = make_artifact(&store, "gone");
    let missing = store
        .add_asset(&AuditCtx::DAEMON, &live, "image/png", &[1, 2, 3])
        .unwrap();
    let wrong = store
        .add_asset(&AuditCtx::DAEMON, &live, "image/png", &[1, 2, 3])
        .unwrap();
    let fine = store
        .add_asset(&AuditCtx::DAEMON, &live, "image/png", &[1])
        .unwrap();
    store
        .add_asset(&AuditCtx::DAEMON, &gone, "image/png", &[9])
        .unwrap();
    store.delete_artifact(&AuditCtx::DAEMON, &gone).unwrap();
    let path_of = |a: &clax_core::model::Asset| {
        clax_core::content::fs::asset_path(&home, &clax_core::content::AssetKey::of(a).unwrap())
    };
    std::fs::remove_file(path_of(&missing)).unwrap();
    std::fs::write(path_of(&wrong), b"longer than recorded").unwrap();
    let tmp = home.assets_dir(&live).join("X.png.tmp");
    std::fs::write(&tmp, b"x").unwrap();
    drop(store);

    let before = doctor_check(&e, &[], "assets");
    assert_eq!(before["ok"], false);
    let detail = before["detail"].as_str().unwrap();
    assert!(
        detail.contains(&format!("{live}:{}", missing.id)),
        "{detail}"
    );
    assert!(detail.contains(&format!("{live}:{}", wrong.id)), "{detail}");
    assert!(!detail.contains(&fine.id), "{detail}");
    assert!(detail.contains("X.png.tmp"), "{detail}");

    // Rows of the soft-deleted artifact are cleared; the live artifact's broken
    // rows are reported but never deleted, so the check still fails on them.
    let after = doctor_check(&e, &["--fix"], "assets");
    assert!(!tmp.exists());
    let detail = after["detail"].as_str().unwrap();
    assert!(!detail.contains("X.png.tmp"), "{detail}");
    assert!(detail.contains(&missing.id), "{detail}");
    let store = clax_store::Store::open(&home).unwrap();
    let rows = store.list_all_asset_rows().unwrap();
    assert!(rows.iter().all(|r| !r.artifact_deleted));
    assert_eq!(rows.len(), 3);

    // Once the live problems are repaired by hand the check passes.
    store
        .delete_asset(
            &AuditCtx::DAEMON,
            &clax_core::ArtifactId::parse(&missing.artifact_id).unwrap(),
            &missing.id,
        )
        .unwrap();
    store
        .delete_asset(
            &AuditCtx::DAEMON,
            &clax_core::ArtifactId::parse(&wrong.artifact_id).unwrap(),
            &wrong.id,
        )
        .unwrap();
    drop(store);
    assert_eq!(doctor_check(&e, &[], "assets")["ok"], true);
}

#[test]
fn doctor_fix_deletes_corrupt_rows_of_deleted_artifacts_only() {
    let e = Env::new();
    let home = clax_core::Home::at(e.dir.path().join("ax"));
    let store = clax_store::Store::open(&home).unwrap();
    let live = make_artifact(&store, "live");
    let gone = make_artifact(&store, "gone");
    store.delete_artifact(&AuditCtx::DAEMON, &gone).unwrap();
    drop(store);
    let db = rusqlite::Connection::open(home.db_path()).unwrap();
    db.execute(
        "UPDATE artifacts SET capabilities_json = 'nope' WHERE id = ?1",
        [gone.as_str()],
    )
    .unwrap();
    drop(db);

    let before = doctor_check(&e, &[], "corrupt_rows");
    assert_eq!(before["ok"], false);
    assert_eq!(before["detail"], format!("{gone}:capabilities_json"));
    assert_eq!(doctor_check(&e, &["--fix"], "corrupt_rows")["ok"], true);
    assert_eq!(doctor_check(&e, &[], "corrupt_rows")["ok"], true);

    rusqlite::Connection::open(home.db_path())
        .unwrap()
        .execute(
            "UPDATE artifacts SET capabilities_json = 'nope' WHERE id = ?1",
            [live.as_str()],
        )
        .unwrap();
    let still = doctor_check(&e, &["--fix"], "corrupt_rows");
    assert_eq!(still["ok"], false, "live rows are never deleted");
    assert_eq!(still["detail"], format!("{live}:capabilities_json"));
}

#[test]
fn usage_errors_exit_1_and_help_and_version_exit_0() {
    let e = Env::new();
    e.cmd()
        .arg("frobnicate")
        .assert()
        .failure()
        .code(1)
        .stderr(predicate::str::contains("Usage"));
    e.cmd().assert().failure().code(1);
    e.cmd()
        .args(["publish", "--if-version", "x", "a.html"])
        .assert()
        .failure()
        .code(1);
    e.cmd()
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("publish"));
    e.cmd()
        .arg("--version")
        .assert()
        .success()
        .stdout(predicate::str::contains("clax"));
}

#[test]
fn file_spec_splits_only_when_the_source_exists() {
    let e = Env::new();
    let index = write(e.dir.path(), "index.html", "<title>Specs</title><p>x</p>");
    let odd = write(e.dir.path(), "a=b.js", "1");
    let src = write(e.dir.path(), "src.js", "2");
    let out = e
        .cmd()
        .args([
            "publish",
            "--contract",
            "clax@1.0",
            "--json",
            "--port",
            "0",
            "--file",
        ])
        .arg(&odd)
        .arg("--file")
        .arg(format!("{}=lib/dest.js", src.display()))
        .arg(&index)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let id = serde_json::from_slice::<serde_json::Value>(&out).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let files: serde_json::Value = serde_json::from_slice(
        &e.cmd()
            .args(["list", "--json", "--files", &id])
            .assert()
            .success()
            .get_output()
            .stdout,
    )
    .unwrap();
    assert!(files["files"]["a=b.js"].is_object(), "{files}");
    assert!(files["files"]["lib/dest.js"].is_object(), "{files}");
    assert!(files["files"]["src.js"].is_null(), "{files}");
    e.stop();
}

/// `clax publish` runs the `publish` tool, so it follows the tool's rules:
/// a `--file` published as index.html is refused, as the tool refuses a
/// supporting file of that name, rather than replacing the page.
#[test]
fn publish_follows_the_publish_tools_rules() {
    let e = Env::new();
    let index = write(
        e.dir.path(),
        "index.html",
        "<title>Rules</title><p>page</p>",
    );
    let other = write(e.dir.path(), "other.html", "<p>other</p>");
    e.cmd()
        .args(["publish", "--contract", "clax@1.0", "--port", "0", "--file"])
        .arg(format!("{}=index.html", other.display()))
        .arg(&index)
        .assert()
        .failure()
        .stderr(predicate::str::contains("invalid_args"))
        .stderr(predicate::str::contains("index.html"));
    e.stop();
}

#[test]
fn publish_says_which_root_contract_a_page_that_named_none_was_given() {
    let e = Env::new();
    let index = write(
        e.dir.path(),
        "index.html",
        "<title>Plain</title><p>page</p>",
    );
    e.cmd()
        .args(["publish", "--port", "0"])
        .arg(&index)
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "warning: no contract was declared, so this version is served under \"clax@1.0\"",
        ));
    // One that names its contract is told nothing, and --json carries the
    // warnings as the daemon gave them.
    e.cmd()
        .args(["publish", "--contract", "clax@1.0", "--title", "Named"])
        .arg(&index)
        .assert()
        .success()
        .stdout(predicate::str::contains("warning:").not());
    let out = e
        .cmd()
        .args(["publish", "--json", "--title", "Json"])
        .arg(&index)
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(
        v["warnings"][0]
            .as_str()
            .is_some_and(|w| w.contains("served under \"clax@1.0\"")),
        "{v}"
    );
    e.stop();
}

#[test]
fn doctor_lists_the_new_checks() {
    let e = Env::new();
    for n in ["stale_files", "assets"] {
        assert_eq!(doctor_check(&e, &[], n)["ok"], true, "{n}");
    }
}

#[test]
fn doctor_fix_refuses_while_a_daemon_is_live() {
    let e = Env::new();
    e.cmd().args(["serve", "--port", "0"]).assert().success();
    let versions = {
        let home = clax_core::Home::at(e.dir.path().join("ax"));
        let store = clax_store::Store::open(&home).unwrap();
        let id = make_artifact(&store, "A");
        home.artifact_dir(&id).join("versions")
    };
    std::fs::create_dir_all(versions.join(".tmp-x")).unwrap();
    e.cmd()
        .args(["doctor", "--fix"])
        .assert()
        .failure()
        .code(1)
        .stderr(predicate::str::contains(
            "doctor --fix needs the daemon stopped; run `clax stop` first",
        ));
    assert!(versions.join(".tmp-x").exists(), "nothing was touched");
    e.stop();
    let out = e.cmd().args(["doctor", "--fix"]).output().unwrap();
    assert!(
        String::from_utf8_lossy(&out.stdout).contains(".tmp-x"),
        "the summary names the path"
    );
    assert!(!versions.join(".tmp-x").exists());
}

#[test]
fn publish_takes_a_new_artifacts_title_from_the_page_or_leaves_it_untitled() {
    let e = Env::new();
    let titled = write(
        e.dir.path(),
        "titled.html",
        "<title>From &lt;page&gt;</title><p>",
    );
    let out = e
        .cmd()
        .args(["publish", "--contract", "clax@1.0", "--json", "--port", "0"])
        .arg(&titled)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let id = serde_json::from_slice::<serde_json::Value>(&out).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let list: serde_json::Value = serde_json::from_slice(
        &e.cmd()
            .args(["list", "--json"])
            .assert()
            .success()
            .get_output()
            .stdout,
    )
    .unwrap();
    assert_eq!(list["artifacts"][0]["title"], "From <page>");

    // A page that names no title makes an untitled artifact, shown as
    // `Untitled`.
    let bare = write(e.dir.path(), "bare.html", "<p>no title");
    let out = e
        .cmd()
        .args(["publish", "--json"])
        .arg(&bare)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let untitled = serde_json::from_slice::<serde_json::Value>(&out).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let list: serde_json::Value = serde_json::from_slice(
        &e.cmd()
            .args(["list", "--json"])
            .assert()
            .success()
            .get_output()
            .stdout,
    )
    .unwrap();
    let row = list["artifacts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["id"] == untitled.as_str())
        .unwrap();
    assert_eq!(
        (&row["title"], &row["untitled"]),
        (&"Untitled".into(), &true.into())
    );
    // An update needs no title.
    e.cmd()
        .args(["publish", "--id", &id])
        .arg(&bare)
        .assert()
        .success();
    e.stop();
}

#[test]
fn open_fails_when_the_opener_fails() {
    let e = Env::new();
    let page = write(e.dir.path(), "p.html", "<title>Open</title>");
    let out = e
        .cmd()
        .args(["publish", "--contract", "clax@1.0", "--json", "--port", "0"])
        .arg(&page)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let id = serde_json::from_slice::<serde_json::Value>(&out).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let bin = e.dir.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let fake = |code: u8| {
        for name in ["osascript", "xdg-open"] {
            clax_fake_exe::install(&bin.join(name), &format!("#!/bin/sh\nexit {code}\n"));
        }
    };
    // The fakes exit at once; a debug build waits for them however slowly
    // they start on a loaded machine, so neither counts as still running.
    fake(1);
    e.cmd()
        .env("PATH", &path)
        .env("CLAX_TEST_OPEN_WAIT_MS", "30000")
        .args(["open", &id])
        .assert()
        .failure()
        .stderr(predicate::str::contains("could not open a browser"))
        .stderr(predicate::str::contains(format!("/a/{id}")));
    fake(0);
    e.cmd()
        .env("PATH", &path)
        .env("CLAX_TEST_OPEN_WAIT_MS", "30000")
        .args(["open", &id])
        .assert()
        .success()
        .stdout(predicate::str::contains(format!("/a/{id}")));
    e.stop();
}

#[test]
fn open_hands_the_browser_a_login_link_and_prints_none() {
    let e = Env::new();
    let page = write(e.dir.path(), "l.html", "<title>Login</title><p>hi");
    let out = e
        .cmd()
        .args(["publish", "--contract", "clax@1.0", "--json", "--port", "0"])
        .arg(&page)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let id = serde_json::from_slice::<serde_json::Value>(&out).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    // `clax status` says whether a browser is signed in, and with none,
    // what signs one in.
    let signed_in = || {
        let out = e
            .cmd()
            .args(["status", "--json"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        serde_json::from_slice::<serde_json::Value>(&out).unwrap()["browser_signed_in"]
            .as_bool()
            .expect("browser_signed_in")
    };
    assert!(!signed_in(), "no browser has signed in yet");
    e.cmd()
        .args(["status"])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "no browser is signed in: `clax open` signs yours in",
        ));
    let bin = e.dir.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let opened = bin.join("got");
    for name in ["osascript", "xdg-open"] {
        clax_fake_exe::install(&bin.join(name), clax_testkit::opener::RECORDING_OPENER);
    }
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let printed = e
        .cmd()
        .env("PATH", &path)
        .env("CLAX_TEST_OPEN_WAIT_MS", "30000")
        .args(["open", &id])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let printed = String::from_utf8(printed).unwrap();
    assert!(printed.trim().ends_with(&format!("/a/{id}")), "{printed}");
    assert!(
        !printed.contains("code="),
        "the link is never printed: {printed}"
    );
    // On macOS the link reaches `osascript` on its standard input, never in
    // its arguments, which every user of the machine can read; elsewhere
    // `xdg-open` takes it as its one argument.
    let link = clax_testkit::opener::recorded_url(&std::fs::read_to_string(&opened).unwrap());
    assert!(link.contains("/login?code=cxi_"), "{link}");
    assert!(link.ends_with(&format!("next=%2Fa%2F{id}")), "{link}");
    // `clax login` prints a fresh link, the gallery's without a path, that
    // signs a browser in once.
    let out = e
        .cmd()
        .args(["login", "--json"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let url = serde_json::from_slice::<serde_json::Value>(&out).unwrap()["url"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        url.contains("/login?code=cxi_") && url.ends_with("next=%2F"),
        "{url}"
    );
    let browser = reqwest::blocking::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let signed = browser.get(&url).send().unwrap();
    assert_eq!(signed.status(), 200);
    assert_eq!(browser.get(&url).send().unwrap().status(), 410);
    // `clax logout` ends every browser session: the cookie that login set
    // opens nothing after.
    let cookie = signed
        .headers()
        .get_all("set-cookie")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .map(|v| v.split(';').next().unwrap_or("").to_string())
        .find(|c| c.starts_with("clax_owner_"))
        .expect("an owner cookie");
    let proof = clax_testkit::login_page_proof(&signed.text().unwrap());
    let base = url.split("/login?").next().unwrap().to_string();
    let token = |cookie: &str| {
        browser
            .get(format!("{base}/api/token"))
            .header("cookie", cookie)
            .header(clax_http::local_trust::PROOF_HEADER, &proof)
            .send()
            .unwrap()
            .status()
    };
    assert_eq!(token(&cookie), 200);
    assert!(signed_in(), "the login signed one in");
    let out = e
        .cmd()
        .args(["logout", "--json"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let ended = serde_json::from_slice::<serde_json::Value>(&out).unwrap()["ended"]
        .as_u64()
        .unwrap();
    assert!(ended >= 1, "{ended}");
    assert_eq!(token(&cookie), 401);
    assert!(!signed_in(), "logout ended it");
    e.cmd()
        .args(["login", "a/x"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("invalid_path"));
    e.stop();
}

#[test]
fn read_prints_the_read_tool_result() {
    let e = Env::new();
    let page = write(e.dir.path(), "r/index.html", "<title>Read</title><p>v1");
    write(e.dir.path(), "r/app.js", "console.log(1)");
    let out = e
        .cmd()
        .args([
            "publish",
            "--contract",
            "clax@1.0",
            "--json",
            "--port",
            "0",
            "--file",
        ])
        .arg(e.dir.path().join("r/app.js"))
        .arg(&page)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let pubd: serde_json::Value = serde_json::from_slice(&out).unwrap();
    let id = pubd["id"].as_str().unwrap().to_string();
    write(e.dir.path(), "r/index.html", "<title>Read</title><p>v2");
    e.cmd()
        .args(["publish", "--id", &id])
        .arg(&page)
        .assert()
        .success();
    let json = |args: &[&str]| -> serde_json::Value {
        serde_json::from_slice(&e.cmd().args(args).assert().success().get_output().stdout).unwrap()
    };
    let r = json(&["read", "--json", &id]);
    assert_eq!(
        r,
        serde_json::json!({
            "artifact_id": id,
            "version": 2,
            "path": "index.html",
            "content_type": "text/html",
            "truncated": false,
            "size": 24,
            "content": "<title>Read</title><p>v2",
            "feedback": [],
        })
    );
    let r = json(&[
        "read",
        "--json",
        pubd["url"].as_str().unwrap(),
        "--version",
        "1",
        "--path",
        "app.js",
        "--max-bytes",
        "7",
    ]);
    assert_eq!(r["version"], 1);
    assert_eq!(r["path"], "app.js");
    assert_eq!(r["truncated"], true);
    assert_eq!(r["content"], "console");

    e.cmd()
        .args(["read", &id])
        .assert()
        .success()
        .stdout("<title>Read</title><p>v2");
    e.cmd()
        .args(["read", &id, "--path", "nope.css"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("not_found"));
    e.stop();
}

#[test]
fn asset_upload_prints_the_asset_upload_tool_result() {
    let e = Env::new();
    let page = write(e.dir.path(), "index.html", "<title>Assets</title>");
    let out = e
        .cmd()
        .args(["publish", "--contract", "clax@1.0", "--json", "--port", "0"])
        .arg(&page)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let id = serde_json::from_slice::<serde_json::Value>(&out).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    std::fs::write(e.dir.path().join("a.png"), [1u8, 2, 3]).unwrap();
    std::fs::write(e.dir.path().join("b.txt"), "hello").unwrap();
    // Relative paths resolve against the working directory.
    let out = e
        .cmd()
        .current_dir(e.dir.path())
        .args(["asset", "upload", "--json", &id, "a.png", "b.txt"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let r: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(r["feedback"], serde_json::json!([]));
    let assets = r["assets"].as_array().unwrap();
    assert_eq!(assets.len(), 2, "{r}");
    assert_eq!(assets[0]["content_type"], "image/png");
    assert_eq!(assets[0]["size"], 3);
    assert_eq!(assets[1]["content_type"], "text/plain");
    assert!(assets[0]["id"].is_string());
    let url = assets[0]["url"].as_str().unwrap();
    assert!(
        url.starts_with(&format!("http://{id}.localhost:")) && url.contains("/_clax/blob/"),
        "{url}"
    );

    let text = e
        .cmd()
        .current_dir(e.dir.path())
        .args(["asset", "upload", &id, "a.png"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    assert!(String::from_utf8(text).unwrap().contains("/_clax/blob/"));
    e.cmd()
        .args(["asset", "upload", &id, "/no/such/file.png"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("file_unreadable"));
    e.stop();
}

#[test]
fn the_shim_serves_only_claude_and_codex() {
    let e = Env::new();
    e.cmd()
        .args(["mcp", "--agent", "pi"])
        .write_stdin("")
        .timeout(clax_testkit::HANG)
        .assert()
        .failure()
        .code(1)
        .stderr(predicate::str::contains("invalid value 'pi'"));
    e.cmd()
        .args(["hook", "--agent", "pi", "session-start"])
        .write_stdin("")
        .assert()
        .success()
        .stderr(predicate::str::contains("invalid value 'pi'"));
}

#[test]
fn doctor_reports_codex_push_from_the_daemons_path() {
    let e = Env::new();
    let bin_dir = e.dir.path().join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let codex = clax_fake_exe::install(&bin_dir.join("codex"), "#!/bin/sh\nexit 0\n");
    let path = format!(
        "{}:{}",
        bin_dir.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    // This test is about push: it lets the daemon look on its PATH.
    e.cmd()
        .env_remove("CLAX_CODEX_BIN")
        .env("PATH", &path)
        .args(["serve", "--port", "0"])
        .assert()
        .success();
    let push = doctor_check(&e, &["--agent", "codex"], "codex_push");
    assert_eq!(push["ok"], true);
    let detail = push["detail"].as_str().unwrap();
    assert!(
        detail.contains(&codex.display().to_string()) && detail.contains("found on PATH"),
        "{detail}"
    );
    let info: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(e.dir.path().join("ax/daemon.json")).unwrap(),
    )
    .unwrap();
    reqwest::blocking::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .post(format!("http://127.0.0.1:{}/api/sessions", info["port"]))
        .bearer_auth(info["token"].as_str().unwrap())
        .json(&serde_json::json!({"harness": "codex", "cwd": "/w", "pid": 1, "parent_pid": 2}))
        .send()
        .unwrap();
    let sessions = doctor_check(&e, &["--agent", "codex"], "codex_sessions");
    assert_eq!(sessions["ok"], false);
    let mcp = doctor_check(&e, &["--agent", "codex"], "mcp");
    assert_eq!(mcp["ok"], true, "{mcp}");
    let feedback = doctor_check(&e, &["--agent", "codex"], "feedback");
    assert_eq!(feedback["ok"], true, "{feedback}");
    assert!(
        feedback["detail"]
            .as_str()
            .unwrap()
            .contains("0 watch(es), 0 with replies armed; push off: "),
        "{feedback}"
    );
    assert!(
        sessions["detail"]
            .as_str()
            .unwrap()
            .contains("features.hooks = true")
    );
    e.stop();
}

#[test]
fn every_hook_run_appends_a_line_to_hooks_log() {
    let e = Env::new();
    e.cmd()
        .args(["hook", "--agent", "codex", "stop"])
        .write_stdin("{}")
        .assert()
        .success()
        .stdout("")
        .stderr(predicate::str::contains("no clax daemon is running"));
    e.cmd()
        .args(["hook", "--agent", "pi", "session-start"])
        .write_stdin("")
        .assert()
        .success();
    let log = crate::common::as_clax(
        &std::fs::read_to_string(e.dir.path().join("ax/logs/hooks.log")).unwrap(),
    );
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(lines.len(), 2, "{log}");
    let bin = crate::common::clax();
    assert!(
        lines[0].contains(&format!(
            " hook agent=codex event=stop bin={} duration_ms=",
            bin.display()
        )) && lines[0].ends_with(" exit=0 stderr=\"no clax daemon is running\""),
        "{}",
        lines[0]
    );
    assert!(
        lines[1].contains(" hook agent=pi event=- ") && lines[1].contains("invalid value 'pi'"),
        "{}",
        lines[1]
    );
}

#[test]
fn doctor_agent_checks_each_layer_of_the_integration() {
    let e = Env::new();
    // A Codex cache copy whose manifest version matches this binary but whose
    // skill has no generated tools block: plugin passes, skill is stale.
    let root = &format!(
        ".codex/plugins/cache/clax/clax/{}",
        env!("CARGO_PKG_VERSION")
    );
    write(
        e.dir.path(),
        &format!("{root}/.codex-plugin/plugin.json"),
        &serde_json::json!({"name": "clax", "version": env!("CARGO_PKG_VERSION")}).to_string(),
    );
    write(
        e.dir.path(),
        &format!("{root}/skills/clax/SKILL.md"),
        "# Clax\n\nThe tools are exposed as the `clax` MCP server (`publish`).\n",
    );
    e.cmd()
        .args(["hook", "--agent", "codex", "stop"])
        .write_stdin("{}")
        .assert()
        .success();
    // The plugins run this binary: CLAX_BIN names it, and PATH holds no clax.
    let out = e
        .cmd()
        .args(["doctor", "--agent", "codex", "--json"])
        .env("CLAX_BIN", crate::common::clax())
        .env(
            "PATH",
            crate::common::system_path_without(e.dir.path(), &["clax"]),
        )
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let checks = v["checks"].as_array().unwrap();
    let by_name = |n: &str| {
        checks
            .iter()
            .find(|c| c["name"] == n)
            .unwrap_or_else(|| panic!("no {n} check in {v}"))
            .clone()
    };
    for n in ["home", "daemon", "db_integrity", "codex_push"] {
        by_name(n);
    }
    let binary = by_name("binary");
    assert_eq!(binary["ok"], true, "{binary}");
    let detail = binary["detail"].as_str().unwrap();
    assert!(detail.contains(env!("CARGO_PKG_VERSION")), "{detail}");
    assert!(
        detail.contains(&format!(
            "the plugins run: {} (clax {}), from CLAX_BIN",
            crate::common::clax().display(),
            env!("CARGO_PKG_VERSION")
        )),
        "{detail}"
    );
    assert_eq!(by_name("upgrade")["ok"], true);
    let plugin = by_name("plugin");
    assert_eq!(plugin["ok"], true, "{plugin}");
    assert!(
        plugin["detail"].as_str().unwrap().contains(root),
        "{plugin}"
    );
    let skill = by_name("skill");
    assert_eq!(skill["ok"], false);
    assert!(
        skill["detail"]
            .as_str()
            .unwrap()
            .starts_with("stale skill:")
            && skill["detail"]
                .as_str()
                .unwrap()
                .contains("codex plugin add clax@clax"),
        "{skill}"
    );
    let mcp = by_name("mcp");
    assert_eq!(mcp["ok"], false);
    assert!(
        mcp["detail"]
            .as_str()
            .unwrap()
            .contains("no daemon is running"),
        "{mcp}"
    );
    let hooks = by_name("hooks");
    assert_eq!(hooks["ok"], true);
    assert!(
        hooks["detail"]
            .as_str()
            .unwrap()
            .contains("agent=codex event=stop"),
        "{hooks}"
    );
    assert_eq!(by_name("feedback")["ok"], false);
    for n in ["name", "ok", "detail"] {
        assert!(checks.iter().all(|c| c.get(n).is_some()), "{n}");
    }

    // Every harness is accepted; the text form names each layer. Without
    // CLAX_BIN or the bin setting, the plugins run the release they pin, or
    // nothing while none is pinned; a clax on PATH is never theirs.
    let pinned = include_str!("../../../scripts/ensure-clax.sh")
        .lines()
        .any(|l| l.starts_with("PINNED_VERSION=\"") && l != "PINNED_VERSION=\"\"");
    for agent in ["claude", "pi"] {
        let out = e
            .cmd()
            .args(["doctor", "--agent", agent])
            .env_remove("CLAX_BIN")
            .env(
                "PATH",
                crate::common::system_path_without(e.dir.path(), &["clax"]),
            )
            .output()
            .unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        if pinned {
            assert!(
                text.contains("ok   binary") && text.contains("the managed install of clax"),
                "{text}"
            );
        } else {
            assert!(
                text.contains("FAIL binary")
                    && text.contains("the plugins run: nothing: the plugin pins no Clax release"),
                "{text}"
            );
        }
        for n in [
            "binary", "upgrade", "plugin", "skill", "mcp", "hooks", "feedback",
        ] {
            assert!(text.contains(&format!(" {n} ")), "{agent}: {n} in {text}");
        }
        assert!(!text.contains("codex_push"), "{text}");
    }
}

/// `src`'s files copied under `dst`, as `agy plugin install` copies a plugin.
fn copy_tree(src: &std::path::Path, dst: &std::path::Path) {
    std::fs::create_dir_all(dst).unwrap();
    for entry in std::fs::read_dir(src).unwrap() {
        let from = entry.unwrap().path();
        let to = dst.join(from.file_name().unwrap());
        if from.is_dir() {
            copy_tree(&from, &to);
        } else {
            std::fs::copy(&from, &to).unwrap();
        }
    }
}

#[test]
fn doctor_agent_checks_an_antigravity_install() {
    let e = Env::new();
    let installed = e.dir.path().join(".gemini/config/plugins/clax-antigravity");
    let source = clax_fake_exe::repo().join("plugins/clax-antigravity");
    copy_tree(&source, &installed);
    write(
        e.dir.path(),
        ".gemini/antigravity-cli/settings.json",
        r#"{"permissions":{"allow":["mcp(clax-antigravity_clax/*)"]}}"#,
    );
    write(
        e.dir.path(),
        "ax/logs/hooks.log",
        "t1 standdown mode=mcp agent=claude host=antigravity\nt2 standdown mode=hook agent=claude host=antigravity\nt3 standdown mode=hook agent=claude host=grok\n",
    );
    let agy_dir = e.dir.path().join("agy-bin");
    clax_fake_exe::install(&agy_dir.join("agy"), "#!/bin/sh\necho 1.5.18\n");
    let path = std::env::join_paths(std::iter::once(agy_dir).chain(std::env::split_paths(
        &crate::common::system_path_without(e.dir.path(), &["clax", "agy"]),
    )))
    .unwrap();
    e.cmd().args(["serve", "--port", "0"]).assert().success();
    let info: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(e.dir.path().join("ax/daemon.json")).unwrap(),
    )
    .unwrap();
    let http = reqwest::blocking::Client::builder()
        .no_proxy()
        .build()
        .unwrap();
    let register = |body: serde_json::Value| -> String {
        let v: serde_json::Value = http
            .post(format!("http://127.0.0.1:{}/api/sessions", info["port"]))
            .bearer_auth(info["token"].as_str().unwrap())
            .json(&body)
            .send()
            .unwrap()
            .json()
            .unwrap();
        v["session"]["id"]
            .as_str()
            .unwrap_or_else(|| panic!("{v}"))
            .to_string()
    };
    let with_id = register(serde_json::json!({
        "harness": "antigravity", "harness_session_id": "conv-1",
        "cwd": "/w", "pid": 1, "parent_pid": 2
    }));
    let without_id = register(serde_json::json!({
        "harness": "antigravity", "cwd": "/w", "pid": 1, "parent_pid": 3
    }));

    let doctor = |args: &[&str]| {
        e.cmd()
            .args(["doctor", "--agent", "antigravity"])
            .args(args)
            .env("PATH", &path)
            .output()
            .unwrap()
    };
    let checks = || -> Vec<serde_json::Value> {
        let v: serde_json::Value = serde_json::from_slice(&doctor(&["--json"]).stdout).unwrap();
        v["checks"].as_array().unwrap().clone()
    };
    let by_name = |checks: &[serde_json::Value], n: &str| {
        checks
            .iter()
            .find(|c| c["name"] == n)
            .unwrap_or_else(|| panic!("no {n} check in {checks:?}"))
            .clone()
    };
    let all = checks();
    let names: Vec<&str> = all.iter().filter_map(|c| c["name"].as_str()).collect();
    let tail = &names[names.iter().position(|n| *n == "binary").unwrap()..];
    assert_eq!(
        tail,
        [
            "binary",
            "upgrade",
            "plugin",
            "skill",
            "mcp",
            "hooks",
            "feedback",
            "antigravity",
            "antigravity_permissions",
            "antigravity_sessions",
            "claude_copy",
        ]
    );
    let plugin = by_name(&all, "plugin");
    assert_eq!(plugin["ok"], true, "{plugin}");
    assert!(
        plugin["detail"]
            .as_str()
            .unwrap()
            .contains(&installed.display().to_string()),
        "{plugin}"
    );
    let skill = by_name(&all, "skill");
    assert_eq!(skill["ok"], true, "{skill}");
    let agy = by_name(&all, "antigravity");
    assert_eq!(agy["ok"], true, "{agy}");
    assert_eq!(agy["detail"], "agy 1.5.18");
    let permissions = by_name(&all, "antigravity_permissions");
    assert_eq!(permissions["ok"], true, "{permissions}");
    assert_eq!(permissions.get("warn"), None, "{permissions}");
    let mcp = by_name(&all, "mcp");
    assert_eq!(mcp["ok"], true, "{mcp}");
    let sessions = by_name(&all, "antigravity_sessions");
    assert_eq!(sessions["ok"], true, "{sessions}");
    assert_eq!(sessions["warn"], true, "{sessions}");
    let detail = sessions["detail"].as_str().unwrap();
    assert!(
        detail.starts_with(&format!(
            "session {without_id} (pid 1) has no conversation ID"
        )) && !detail.contains(&with_id),
        "{detail}"
    );
    let copy = by_name(&all, "claude_copy");
    let detail = copy["detail"].as_str().unwrap();
    assert!(
        detail.contains("stood down 2 time(s)")
            && detail.contains("no longer installed")
            && !detail.contains("uninstall"),
        "{copy}"
    );
    let claude_copy = e.dir.path().join(".gemini/config/plugins/clax");
    std::fs::create_dir_all(&claude_copy).unwrap();
    let copy = by_name(&checks(), "claude_copy");
    let detail = copy["detail"].as_str().unwrap();
    assert!(
        detail.starts_with(
            "the Claude Code plugin is installed in Antigravity and stood down 2 time(s)"
        ) && detail.ends_with("`agy plugin uninstall clax` removes the copy"),
        "{copy}"
    );
    std::fs::remove_dir(&claude_copy).unwrap();

    // Each reference file the plugin ships is part of the skill.
    let references = installed.join("skills/clax/references");
    let mut names: Vec<_> = std::fs::read_dir(&references)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    names.sort();
    assert!(!names.is_empty());
    for name in names {
        let file = references.join(&name);
        let text = std::fs::read(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        let skill = by_name(&checks(), "skill");
        assert_eq!(skill["ok"], false, "{name:?}: {skill}");
        assert_eq!(
            skill["detail"],
            format!(
                "stale skill: {} is missing; reinstall with `clax init --agent antigravity`",
                file.display()
            )
        );
        std::fs::write(&file, text).unwrap();
    }

    let text = String::from_utf8(doctor(&[]).stdout).unwrap();
    for n in [
        "antigravity",
        "antigravity_permissions",
        "antigravity_sessions",
        "claude_copy",
    ] {
        assert!(text.contains(&format!(" {n} ")), "{n} in {text}");
    }

    // Without the rule: a warning, printed `warn`, not a failure.
    write(
        e.dir.path(),
        ".gemini/antigravity-cli/settings.json",
        r#"{"permissions":{"allow":[]}}"#,
    );
    let permissions = by_name(&checks(), "antigravity_permissions");
    assert_eq!(permissions["ok"], true, "{permissions}");
    assert_eq!(permissions["warn"], true, "{permissions}");
    assert!(
        permissions["detail"]
            .as_str()
            .unwrap()
            .contains("clax init --agent antigravity"),
        "{permissions}"
    );
    let text = String::from_utf8(doctor(&[]).stdout).unwrap();
    assert!(
        text.lines()
            .any(|l| l.starts_with("warn antigravity_permissions ")),
        "{text}"
    );
    e.stop();
}

const NO_SESSION_NOTE: &str = "note: published without an agent session; comments on this page will wait until an agent session watches it";

#[test]
fn publish_says_when_no_agent_session_will_get_the_comments() {
    let e = Env::new();
    let index = write(e.dir.path(), "p/index.html", "<title>Solo</title><p>1");
    let out = e
        .cmd()
        .args(["publish", "--contract", "clax@1.0", "--port", "0"])
        .arg(&index)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let text = String::from_utf8(out).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert!(lines[0].starts_with("published v1 at "), "{text}");
    assert_eq!(lines.get(1), Some(&NO_SESSION_NOTE), "{text}");
    let v: serde_json::Value = serde_json::from_slice(
        &e.cmd()
            .args(["publish", "--contract", "clax@1.0", "--port", "0", "--json"])
            .arg(&index)
            .assert()
            .success()
            .get_output()
            .stdout,
    )
    .unwrap();
    assert!(v["session"].is_null(), "{v}");
    assert!(v.get("session").is_some(), "{v}");

    // An artifact an agent session owns: a CLI update keeps its session.
    let info: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(e.dir.path().join("ax/daemon.json")).unwrap(),
    )
    .unwrap();
    let http = reqwest::blocking::Client::builder()
        .no_proxy()
        .build()
        .unwrap();
    let base = format!("http://127.0.0.1:{}", info["port"]);
    let token = info["token"].as_str().unwrap();
    let session: serde_json::Value = http
        .post(format!("{base}/api/sessions"))
        .bearer_auth(token)
        .json(&serde_json::json!({"harness": "claude", "cwd": "/w"}))
        .send()
        .unwrap()
        .json()
        .unwrap();
    let sid = session["session"]["id"].as_str().unwrap();
    let created: serde_json::Value = http
        .post(format!("{base}/api/artifacts"))
        .bearer_auth(token)
        .header("X-Clax-Session", sid)
        .json(&serde_json::json!({"contract": "clax@1.0", "title": "Owned", "files": {"index.html": {"content": "<p>", "encoding": "utf8"}}}))
        .send()
        .unwrap()
        .json()
        .unwrap();
    let id = created["artifact"]["id"].as_str().unwrap();
    let out = e
        .cmd()
        .args(["publish", "--port", "0", "--id", id])
        .arg(&index)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let text = String::from_utf8(out).unwrap();
    assert!(!text.contains("note:"), "{text}");
    let v: serde_json::Value = serde_json::from_slice(
        &e.cmd()
            .args(["publish", "--port", "0", "--json", "--id", id])
            .arg(&index)
            .assert()
            .success()
            .get_output()
            .stdout,
    )
    .unwrap();
    assert_eq!(v["session"], sid, "{v}");
    e.stop();
}

#[test]
fn a_daemon_started_without_port_uses_the_homes_serve_port() {
    // The test frees a kernel-picked port before the daemon binds it, so
    // another process can take it in between; the daemon then moves to a
    // nearby port. Try again with a fresh port until one stays free.
    for _ in 0..5 {
        let e = Env::new();
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        std::fs::create_dir_all(e.dir.path().join("ax")).unwrap();
        std::fs::write(
            e.dir.path().join("ax/config.toml"),
            format!("[serve]\nport = {port}\n"),
        )
        .unwrap();
        let out = e.cmd().args(["serve", "--json"]).output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let got = v["port"].as_u64().unwrap();
        e.stop();
        if got == u64::from(port) {
            return;
        }
    }
    panic!("five kernel-picked ports were all taken before the daemon bound them");
}

#[test]
fn doctor_and_status_name_a_config_that_does_not_parse() {
    let e = Env::new();
    std::fs::create_dir_all(e.dir.path().join("ax")).unwrap();
    std::fs::write(e.dir.path().join("ax/config.toml"), "[serve\nport = 1\n").unwrap();
    let c = doctor_check(&e, &[], "config");
    assert_eq!(c["ok"], false, "{c}");
    assert!(c["detail"].as_str().unwrap().contains("config.toml"), "{c}");
    let out = e.cmd().arg("status").output().unwrap();
    assert!(out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("config.toml"), "{err}");
}

#[test]
fn doctor_reports_the_homes_serve_port() {
    let e = Env::new();
    std::fs::create_dir_all(e.dir.path().join("ax")).unwrap();
    std::fs::write(
        e.dir.path().join("ax/config.toml"),
        "[serve]\nport = 7481\n",
    )
    .unwrap();
    let c = doctor_check(&e, &[], "config");
    assert_eq!(c["ok"], true, "{c}");
    assert_eq!(c["detail"], "[serve] port = 7481");
}

#[test]
fn haiku_prints_one_of_ten() {
    let e = Env::new();
    let out = e.cmd().args(["haiku", "--json"]).output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["haiku"].as_str().unwrap().lines().count(), 3);
}

#[test]
fn publish_takes_a_note_and_addresses() {
    let e = Env::new();
    let index = write(
        e.dir.path(),
        "n/index.html",
        "<title>Noted</title><main><h2>Goals</h2></main>",
    );
    let v: serde_json::Value = serde_json::from_slice(
        &e.cmd()
            .args(["publish", "--contract", "clax@1.0", "--json", "--port", "0"])
            .arg(&index)
            .assert()
            .success()
            .get_output()
            .stdout,
    )
    .unwrap();
    let id = v["id"].as_str().unwrap().to_string();
    let bad = e
        .cmd()
        .args([
            "publish",
            "--json",
            "--id",
            &id,
            "--addresses",
            "01J9ZZZZZZZZZZZZZZZZZZZZZZ",
        ])
        .arg(&index)
        .assert()
        .failure();
    assert!(String::from_utf8_lossy(&bad.get_output().stderr).contains("unknown_thread"));
    let v2: serde_json::Value = serde_json::from_slice(
        &e.cmd()
            .args([
                "publish",
                "--json",
                "--id",
                &id,
                "--note",
                "Tighter spacing",
            ])
            .arg(&index)
            .assert()
            .success()
            .get_output()
            .stdout,
    )
    .unwrap();
    assert_eq!(v2["version"], 2);
    assert_eq!(v2["note"], "Tighter spacing");
    assert_eq!(v2["addressed"], serde_json::json!([]));
}

/// Runs `clax hook --agent codex session-start` as the child of a fake
/// `codex` started with `codex_args`, so the hook's nearest Codex is that
/// one whatever runs the tests; its stdout.
fn codex_session_start(e: &Env, codex_args: &[&str]) -> String {
    let fake = e.dir.path().join("fakebin/codex");
    if !fake.exists() {
        clax_fake_exe::install(
            &fake,
            "#!/bin/sh\n\"$CLAX_UNDER_TEST\" hook --agent codex session-start\nstatus=$?\nexit $status\n",
        );
    }
    let mut c = Command::new(&fake);
    c.args(codex_args)
        .env("CLAX_UNDER_TEST", crate::common::clax())
        .env("CLAX_HOME", e.dir.path().join("ax"))
        .env("CLAX_CODEX_BIN", "")
        .env("HOME", e.dir.path())
        .env(
            "PATH",
            crate::common::system_path_without(e.dir.path(), &["clax"]),
        );
    for var in [
        "CODEX_HOME",
        "CLAUDE_CONFIG_DIR",
        "PI_CODING_AGENT_DIR",
        "CLAUDE_PLUGIN_ROOT",
        "PLUGIN_ROOT",
    ] {
        c.env_remove(var);
    }
    let out = c.write_stdin("{}").output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn a_codex_session_start_tells_the_person_once_which_tools_codex_asks_about() {
    let e = Env::new();
    let cfg = e.dir.path().join(".codex/config.toml");
    std::fs::create_dir_all(cfg.parent().unwrap()).unwrap();
    std::fs::write(&cfg, "[plugins.\"clax@clax\"]\nenabled = true\n").unwrap();
    // Under `codex exec` nobody reads it: neither shown nor recorded.
    assert_eq!(codex_session_start(&e, &["exec", "hi"]), "");
    let first = codex_session_start(&e, &["--model", "m"]);
    let v: serde_json::Value = serde_json::from_str(first.trim()).unwrap();
    let msg = v["systemMessage"].as_str().unwrap();
    assert!(msg.contains("delete"), "{msg}");
    assert!(msg.contains(&cfg.display().to_string()), "{msg}");
    // No `clax` on PATH: the notice names the setting instead of a command.
    assert!(msg.contains("approval_mode = \"approve\""), "{msg}");
    assert_eq!(codex_session_start(&e, &[]), "", "said once");
    assert_eq!(
        std::fs::read_to_string(&cfg).unwrap(),
        "[plugins.\"clax@clax\"]\nenabled = true\n",
        "the hook never writes Codex's config"
    );
}

#[test]
fn toolpath_export_writes_the_history_and_keeps_existing_files() {
    let e = Env::new();
    let index = write(e.dir.path(), "site/index.html", "<p>v1</p>");
    let out = e
        .cmd()
        .args([
            "publish",
            "--contract",
            "clax@1.0",
            "--json",
            "--port",
            "0",
            "--title",
            "Notes",
        ])
        .arg(&index)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let id = serde_json::from_slice::<serde_json::Value>(&out).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let dest = e.dir.path().join("page.path.json");
    let url = format!("http://localhost:7480/a/{id}");
    let summary = e
        .cmd()
        .args(["toolpath", "export", "--json", "--artifact", &url, "-o"])
        .arg(&dest)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let summary: serde_json::Value = serde_json::from_slice(&summary).unwrap();
    let text = std::fs::read_to_string(&dest).unwrap();
    assert_eq!(summary["bytes"], text.len());
    let doc: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(doc["paths"][0]["path"]["id"], format!("clax-artifact-{id}"));
    assert_eq!(
        doc["meta"]["clax"]["selection"]["artifacts"],
        serde_json::json!([id])
    );
    // An existing file is refused, before the daemon is asked, and kept.
    e.cmd()
        .args(["toolpath", "export", "-o"])
        .arg(&dest)
        .assert()
        .failure()
        .stderr(predicate::str::contains("--force"));
    assert_eq!(std::fs::read_to_string(&dest).unwrap(), text);
    // A refusal names the option to use, and writes nothing.
    let jsonl = e.dir.path().join("all.path.jsonl");
    e.cmd()
        .args(["toolpath", "export", "--format", "jsonl", "-o"])
        .arg(&jsonl)
        .assert()
        .failure()
        .stderr(predicate::str::contains("--shape journal"));
    assert!(!jsonl.exists());
    // To stdout, the journal shape as JSONL; the same bytes each time.
    let lines = |e: &Env| {
        e.cmd()
            .args([
                "toolpath",
                "export",
                "--shape",
                "journal",
                "--format",
                "jsonl",
                "--no-text",
            ])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone()
    };
    let first = lines(&e);
    assert_eq!(first, lines(&e));
    let first = String::from_utf8(first).unwrap();
    assert!(first.starts_with("{\"PathOpen\"") && !first.contains("\"Notes\""));
    // --force replaces the file.
    e.cmd()
        .args(["toolpath", "export", "--pretty", "--force", "-o"])
        .arg(&dest)
        .assert()
        .success();
    assert!(
        std::fs::read_to_string(&dest)
            .unwrap()
            .contains("\n  \"paths\": [")
    );
    let status: serde_json::Value = serde_json::from_slice(
        &e.cmd()
            .args(["toolpath", "status", "--json"])
            .assert()
            .success()
            .get_output()
            .stdout,
    )
    .unwrap();
    assert!(status["newest_seq"].as_i64().unwrap() >= 2);
    e.stop();
}

/// A stand-in daemon's daemon.json, removed on drop: it names the test
/// process, which `clax stop` and [`Env`]'s drop must never signal.
struct StandIn(std::path::PathBuf);

impl Drop for StandIn {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// A stand-in daemon on a free port, named by `home`'s daemon.json: it
/// answers `/healthz`, and answers an export with the start of a document
/// and then nothing, holding the connection open.
fn stalling_daemon(home: &std::path::Path) -> StandIn {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::fs::create_dir_all(home).unwrap();
    std::fs::write(
        home.join("daemon.json"),
        serde_json::json!({
            "port": port, "pid": std::process::id(), "token": "t",
            "started_at": "2026-10-08T00:00:00Z", "bind": "127.0.0.1",
            "version": env!("CARGO_PKG_VERSION"),
        })
        .to_string(),
    )
    .unwrap();
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut line = String::new();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            reader.read_line(&mut line).unwrap();
            loop {
                let mut h = String::new();
                if reader.read_line(&mut h).unwrap() == 0 || h == "\r\n" {
                    break;
                }
            }
            if line.contains("/healthz") {
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                );
            } else {
                let part = b"{\"graph\":{\"id\":\"x\"},\"paths\":[";
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n",
                    part.len()
                );
                let _ = stream.write_all(part);
                let _ = stream.write_all(b"\r\n");
                let _ = stream.flush();
                held.push(stream);
            }
        }
    });
    StandIn(home.join("daemon.json"))
}

#[test]
fn an_interrupted_toolpath_export_removes_its_partial_file() {
    use nix::sys::signal::{Signal, kill};
    let e = Env::new();
    let _daemon = stalling_daemon(&e.dir.path().join("ax"));
    let dest = e.dir.path().join("page.path.json");
    let mut child = std::process::Command::new(crate::common::clax())
        .env("CLAX_HOME", e.dir.path().join("ax"))
        .env("HOME", e.dir.path())
        .env("CLAX_CODEX_BIN", "")
        .args(["toolpath", "export", "-o"])
        .arg(&dest)
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    crate::common::wait_until("the export to start writing", || {
        assert!(child.try_wait().unwrap().is_none(), "the export exited");
        std::fs::metadata(&dest)
            .is_ok_and(|m| m.len() > 0)
            .then_some(())
    });
    kill(
        nix::unistd::Pid::from_raw(child.id() as i32),
        Signal::SIGINT,
    )
    .unwrap();
    let status = child.wait().unwrap();
    assert_eq!(status.code(), Some(130));
    assert!(!dest.exists(), "the partial file is left");
    assert_eq!(
        std::fs::read_dir(e.dir.path())
            .unwrap()
            .filter(|f| {
                f.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with("page.path.json")
            })
            .count(),
        0
    );
}

#[test]
fn list_filters_by_dir_and_project_and_json_includes_description_and_owner_cwd() {
    let e = Env::new();
    e.cmd()
        .args(["serve", "--json", "--port", "0"])
        .assert()
        .success();
    let info: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(e.dir.path().join("ax/daemon.json")).unwrap(),
    )
    .unwrap();
    let base = format!("http://127.0.0.1:{}", info["port"].as_u64().unwrap());
    let token = info["token"].as_str().unwrap().to_string();
    let http = reqwest::blocking::Client::new();

    let root = e.dir.path().canonicalize().unwrap();
    let repo = root.join("cli-proj");
    let sub = repo.join("sub");
    let wt = root.join("cli-proj-wt");
    let wt_sub = wt.join("nested");
    let wt_gitdir = repo.join(".git/worktrees/wt");
    let other = root.join("cli-other");
    for p in [&sub, &wt_sub, &wt_gitdir, &other.join(".git")] {
        std::fs::create_dir_all(p).unwrap();
    }
    std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::write(
        wt.join(".git"),
        format!("gitdir: {}\n", wt_gitdir.display()),
    )
    .unwrap();
    std::fs::write(wt_gitdir.join("commondir"), "../..\n").unwrap();
    std::fs::write(wt_gitdir.join("HEAD"), "ref: refs/heads/feat\n").unwrap();
    std::fs::write(other.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();

    let reg_and_pub = |hsid: &str, cwd: &std::path::Path, title: &str, desc: Option<&str>| {
        let s: serde_json::Value = http
            .post(format!("{base}/api/sessions"))
            .bearer_auth(&token)
            .json(&serde_json::json!({
                "harness": "claude",
                "harness_session_id": hsid,
                "cwd": cwd.to_string_lossy(),
            }))
            .send()
            .unwrap()
            .json()
            .unwrap();
        let sid = s["session"]["id"].as_str().unwrap();
        let mut body = serde_json::json!({
            "title": title,
            "contract": "clax@1.0",
            "files": {"index.html": {"content": "<p>x</p>", "encoding": "utf8"}}
        });
        if let Some(d) = desc {
            body["description"] = serde_json::json!(d);
        }
        let a: serde_json::Value = http
            .post(format!("{base}/api/artifacts"))
            .bearer_auth(&token)
            .header("X-Clax-Session", sid)
            .json(&body)
            .send()
            .unwrap()
            .json()
            .unwrap();
        a["artifact"]["id"].as_str().unwrap().to_string()
    };

    let a_main = reg_and_pub("cli-main", &sub, "Main Page", Some("Repo summary"));
    let a_wt = reg_and_pub("cli-wt", &wt, "Worktree Page", None);
    let a_other = reg_and_pub("cli-other", &other, "Other Page", Some("Other summary"));

    // --dir <worktree-subdir> resolves common git root and returns main + worktree artifacts.
    let by_dir_out = e
        .cmd()
        .args(["list", "--dir"])
        .arg(&wt_sub)
        .arg("--json")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let by_dir: serde_json::Value = serde_json::from_slice(&by_dir_out).unwrap();
    let dir_ids: Vec<&str> = by_dir["artifacts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["id"].as_str().unwrap())
        .collect();
    assert!(
        dir_ids.contains(&a_main.as_str()) && dir_ids.contains(&a_wt.as_str()),
        "{by_dir}"
    );
    assert!(!dir_ids.contains(&a_other.as_str()), "{by_dir}");
    let main_entry = by_dir["artifacts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["id"] == a_main)
        .unwrap();
    assert_eq!(main_entry["description"], "Repo summary");
    assert_eq!(main_entry["owner_cwd"], sub.to_string_lossy().as_ref());

    // --project from inside the linked worktree subdir returns the same project's artifacts.
    let by_proj_out = e
        .cmd()
        .current_dir(&wt_sub)
        .args(["list", "--project", "--json"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let by_proj: serde_json::Value = serde_json::from_slice(&by_proj_out).unwrap();
    let proj_ids: Vec<&str> = by_proj["artifacts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["id"].as_str().unwrap())
        .collect();
    assert!(
        proj_ids.contains(&a_main.as_str()) && proj_ids.contains(&a_wt.as_str()),
        "{by_proj}"
    );
    assert!(!proj_ids.contains(&a_other.as_str()), "{by_proj}");

    // --dir and --project conflict at CLI parse time.
    e.cmd()
        .args(["list", "--project", "--dir"])
        .arg(&wt_sub)
        .assert()
        .failure();

    e.stop();
}
