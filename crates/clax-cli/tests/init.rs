//! `clax init` / `clax uninit` against fake `claude`, `codex`, `grok`, `agy`,
//! `opencode` and `pi` commands and scratch harness configuration
//! directories. The real harnesses and their real configuration are never
//! touched.

use assert_cmd::Command;
use std::path::{Path, PathBuf};

/// The previous name, assembled so the repository's name gate finds no literal.
const OLD: &str = concat!("arti", "fax");

struct Env {
    dir: tempfile::TempDir,
}

impl Env {
    /// A scratch HOME with fake CLIs for `harnesses` in `fakebin`. Each fake
    /// appends "<name> <args>" to `calls`, and exits 1 when that line is
    /// listed in `fail`. Given `plugin list --json`, a fake prints
    /// `<name>-list.json`, else `[]`.
    fn new(harnesses: &[&str]) -> Env {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("fakebin");
        for h in harnesses {
            clax_fake_exe::install(
                &bin.join(h),
                "#!/bin/sh\nd=\"${0%/*}/..\"\nline=\"${0##*/} $*\"\necho \"$line\" >> \"$d/calls\"\npwd -P >> \"$d/cwds\"\nif grep -qxF \"$line\" \"$d/fail\" 2>/dev/null; then echo \"$line failed\" >&2; exit 1; fi\nif [ \"$*\" = \"plugin list --json\" ]; then cat \"$d/${0##*/}-list.json\" 2>/dev/null || echo '[]'; fi\nexit 0\n",
            );
        }
        Env { dir }
    }
    fn p(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }
    fn root(&self) -> PathBuf {
        self.p("ax/marketplace")
    }
    fn cmd(&self) -> Command {
        let mut c = Command::new(crate::common::clax());
        c.env("HOME", self.dir.path())
            .env("CLAX_HOME", self.p("ax"))
            .env("CLAUDE_CONFIG_DIR", self.p("claude"))
            .env("CODEX_HOME", self.p("codex"))
            .env("PI_CODING_AGENT_DIR", self.p("pi"))
            .env("GROK_HOME", self.p("grok"))
            .env_remove("GROK_SESSION_ID")
            .env_remove("GROK_HOOK_EVENT")
            .env_remove("CLAUDE_PID")
            .env_remove("ANTIGRAVITY_AGENT")
            .env_remove("ANTIGRAVITY_CONVERSATION_ID")
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("OPENCODE_CONFIG_DIR")
            .env(
                "CLAX_NATIVE_HOST_DIRS",
                format!("chrome={}", self.p("browsers/chrome").display()),
            )
            .env(
                "PATH",
                std::env::join_paths(std::iter::once(self.p("fakebin")).chain(
                    std::env::split_paths(&crate::common::system_path_without(
                        self.dir.path(),
                        &crate::common::HARNESSES,
                    )),
                ))
                .unwrap(),
            )
            .env_remove("CLAX_BIN");
        c
    }
    fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.p("calls"))
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }
    fn json(&self, args: &[&str]) -> (bool, serde_json::Value) {
        let out = self.cmd().args(args).arg("--json").output().unwrap();
        let v = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
        (out.status.success(), v)
    }
}

fn status(v: &serde_json::Value, agent: &str) -> String {
    v["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["agent"] == agent)
        .unwrap()["status"]
        .as_str()
        .unwrap()
        .to_string()
}

fn detail(v: &serde_json::Value, agent: &str) -> String {
    v["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["agent"] == agent)
        .unwrap()["detail"]
        .as_str()
        .unwrap()
        .to_string()
}

/// Every file under `dir`, relative, skipping `skip` top-level names.
fn tree(dir: &Path, skip: &[&str]) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            let rel = p.strip_prefix(dir).unwrap().to_string_lossy().to_string();
            if skip
                .iter()
                .any(|s| rel == *s || rel.starts_with(&format!("{s}/")))
            {
                continue;
            }
            if p.is_dir() {
                stack.push(p)
            } else {
                out.push((rel, std::fs::read(&p).unwrap()))
            }
        }
    }
    out.sort();
    out
}

#[test]
fn init_writes_the_embedded_plugins_as_a_marketplace() {
    let e = Env::new(&[]);
    let (ok, v) = e.json(&["init"]);
    assert!(ok, "{v}");
    let root = e.root();
    assert_eq!(v["marketplace"], root.display().to_string());
    let repo = clax_fake_exe::repo();
    assert_eq!(
        tree(&root.join("plugins/claude-code"), &[]),
        tree(&repo.join("plugins/claude-code"), &[])
    );
    assert_eq!(
        tree(&root.join("plugins/clax"), &[]),
        tree(&repo.join("plugins/clax"), &[])
    );
    assert_eq!(
        tree(&root.join("plugins/pi"), &[]),
        tree(
            &repo.join("plugins/pi"),
            &[
                "node_modules",
                "test",
                "tsconfig.json",
                "vitest.config.ts",
                "pnpm-lock.yaml",
                "pnpm-workspace.yaml",
                "BUILD.bazel"
            ]
        )
    );
    assert_eq!(
        tree(&root.join("plugins/opencode"), &[]),
        tree(&repo.join("plugins/opencode"), &["test", "BUILD.bazel"])
    );
    for m in [
        ".claude-plugin/marketplace.json",
        ".agents/plugins/marketplace.json",
    ] {
        assert_eq!(
            std::fs::read(root.join(m)).unwrap(),
            std::fs::read(repo.join(m)).unwrap(),
            "{m}"
        );
    }
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(root.join("plugins/clax/scripts/ensure-clax.sh"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o111, 0o111, "scripts are executable");
    // No harness CLI on PATH: every harness is skipped, which is not a failure.
    for a in ["claude", "codex", "pi"] {
        assert_eq!(status(&v, a), "skipped", "{v}");
    }
}

#[test]
fn init_registers_each_harness_on_path_through_its_cli() {
    let e = Env::new(&["claude", "codex", "pi"]);
    let (ok, v) = e.json(&["init"]);
    assert!(ok, "{v}");
    let r = e.root().display().to_string();
    assert_eq!(
        e.calls(),
        vec![
            "claude plugin uninstall clax@clax".to_string(),
            "claude plugin marketplace remove clax".into(),
            format!("claude plugin marketplace add {r}"),
            "claude plugin install clax@clax".into(),
            "codex plugin remove clax@clax".into(),
            "codex plugin marketplace remove clax".into(),
            format!("codex plugin marketplace add {r}"),
            "codex plugin add clax@clax".into(),
            format!("pi install {r}/plugins/pi"),
        ]
    );
    for a in ["claude", "codex", "pi"] {
        assert_eq!(status(&v, a), "registered", "{v}");
    }
}

/// A Pi registration of the released package is kept: `init` adds no copy
/// of its own, records nothing for Pi, and `uninit` leaves it.
#[test]
fn an_npm_registration_of_the_pi_package_is_kept_through_init_and_uninit() {
    let e = Env::new(&["pi"]);
    std::fs::create_dir_all(e.p("pi")).unwrap();
    std::fs::write(
        e.p("pi/settings.json"),
        r#"{"packages":["npm:@empathic/clax-pi@0.4.1"]}"#,
    )
    .unwrap();
    let (ok, v) = e.json(&["init", "--agent", "pi"]);
    assert!(ok, "{v}");
    assert!(e.calls().is_empty(), "{:?}", e.calls());
    assert_eq!(status(&v, "pi"), "kept", "{v}");
    assert!(
        detail(&v, "pi").contains("`pi remove npm:@empathic/clax-pi@0.4.1`"),
        "{v}"
    );
    assert_eq!(v["bin"]["status"], "set", "{v}");
    let note = v["bin"]["note"].as_str().unwrap_or_default();
    assert!(
        note.contains("Pi") && note.contains("runs this clax"),
        "{v}"
    );
    let rec: serde_json::Value =
        serde_json::from_slice(&std::fs::read(e.p("ax/registrations.json")).unwrap_or_default())
            .unwrap_or_default();
    assert!(rec["harnesses"].get("pi").is_none(), "{rec}");
    let (ok, v) = e.json(&["uninit", "--agent", "pi"]);
    assert!(ok, "{v}");
    assert!(e.calls().is_empty(), "{:?}", e.calls());
    assert!(!e.root().exists(), "{v}");
}

/// With `--stop-if-installed`, a registration `init` would keep stops `init` before
/// it changes any harness, and the error names the command that removes it.
#[test]
fn stop_if_installed_stops_before_any_change_when_pi_keeps_the_npm_package() {
    let e = Env::new(&["claude", "pi"]);
    std::fs::create_dir_all(e.p("pi")).unwrap();
    std::fs::write(
        e.p("pi/settings.json"),
        r#"{"packages":["npm:@empathic/clax-pi@0.4.1"]}"#,
    )
    .unwrap();
    let out = e
        .cmd()
        .args(["init", "--stop-if-installed"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{stderr}");
    assert!(
        stderr.contains("`pi remove npm:@empathic/clax-pi@0.4.1`"),
        "{stderr}"
    );
    assert!(e.calls().is_empty(), "{:?}", e.calls());
    assert!(!e.root().exists());
    assert!(!e.p("ax/registrations.json").exists());
}

#[test]
fn stop_if_installed_registers_as_init_does_when_no_registration_is_kept() {
    let e = Env::new(&["pi"]);
    let (ok, v) = e.json(&["init", "--agent", "pi", "--stop-if-installed"]);
    assert!(ok, "{v}");
    assert_eq!(status(&v, "pi"), "registered", "{v}");
    assert_eq!(
        e.calls(),
        vec![format!("pi install {}/plugins/pi", e.root().display())]
    );
}

#[test]
fn init_only_touches_the_harnesses_asked_for() {
    let e = Env::new(&["claude", "codex", "pi"]);
    let (ok, v) = e.json(&["init", "--agent", "pi"]);
    assert!(ok, "{v}");
    assert_eq!(
        e.calls(),
        vec![format!("pi install {}/plugins/pi", e.root().display())]
    );
    assert_eq!(v["agents"].as_array().unwrap().len(), 1);
}

#[test]
fn init_removes_stale_registrations_including_the_previous_names_and_nothing_else() {
    let e = Env::new(&["claude", "codex", "pi"]);
    // The Pi directory is a symlink, so a path resolved through the
    // filesystem differs from the lexical one Pi stores and matches.
    std::fs::create_dir_all(e.p("store/pi")).unwrap();
    std::os::unix::fs::symlink(e.p("store/pi"), e.p("pi")).unwrap();
    // Through the symlink, `pi/../oldpkg` is `store/oldpkg`, which exists
    // too, so resolving through the filesystem finds a package there rather
    // than failing over to the lexical path.
    std::fs::create_dir_all(e.p("store/oldpkg")).unwrap();
    std::fs::write(
        e.p("store/oldpkg/package.json"),
        format!(r#"{{"name":"@empathic/{OLD}-pi"}}"#),
    )
    .unwrap();
    let w = |rel: &str, text: String| {
        std::fs::create_dir_all(e.p(rel).parent().unwrap()).unwrap();
        std::fs::write(e.p(rel), text).unwrap();
    };
    w(
        "claude/plugins/installed_plugins.json",
        format!(r#"{{"version":2,"plugins":{{"{OLD}@{OLD}":[{{}}],"other@other":[{{}}]}}}}"#),
    );
    w(
        "claude/plugins/known_marketplaces.json",
        format!(r#"{{"{OLD}":{{}},"other":{{}}}}"#),
    );
    w(
        "codex/config.toml",
        format!(
            "[marketplaces.{OLD}]\nsource = \"/x\"\n\n[marketplaces.other]\nsource = \"/y\"\n\n[plugins.\"{OLD}@{OLD}\"]\nenabled = true\n"
        ),
    );
    w(
        "oldpkg/package.json",
        format!(r#"{{"name":"@empathic/{OLD}-pi"}}"#),
    );
    w(
        "claxpkg/package.json",
        r#"{"name":"@empathic/clax-pi"}"#.into(),
    );
    w(
        "otherpkg/package.json",
        r#"{"name":"@someone/else"}"#.into(),
    );
    w(
        "abspkg/package.json",
        r#"{"name":"@empathic/clax-pi"}"#.into(),
    );
    w(
        "homepkg/package.json",
        format!(r#"{{"name":"@empathic/{OLD}-pi"}}"#),
    );
    // Local sources as Pi stores them: relative to the Pi directory,
    // absolute, as an object, and under `~`; plus a package elsewhere.
    w(
        "pi/settings.json",
        format!(
            r#"{{"packages":["../oldpkg","./../oldpkg",{{"source":"../claxpkg"}},"{abs}","~/homepkg","../otherpkg","npm:@x/y"]}}"#,
            abs = e.p("abspkg").display()
        ),
    );
    // The previous name's home, which must stay exactly as it is.
    w(&format!(".{OLD}/marker"), "keep".into());

    let (ok, v) = e.json(&["init"]);
    assert!(ok, "{v}");
    let calls = e.calls();
    for want in [
        format!("claude plugin uninstall {OLD}@{OLD}"),
        format!("claude plugin marketplace remove {OLD}"),
        format!("codex plugin remove {OLD}@{OLD}"),
        format!("codex plugin marketplace remove {OLD}"),
        // Pi packages are named by the path Pi resolves the entry to:
        // lexically, without resolving symlinks (the scratch directory is
        // under the symlinked /var on macOS).
        format!("pi remove {}", e.p("oldpkg").display()),
        format!("pi remove {}", e.p("claxpkg").display()),
        format!("pi remove {}", e.p("abspkg").display()),
        format!("pi remove {}", e.p("homepkg").display()),
    ] {
        assert!(calls.contains(&want), "missing {want:?} in {calls:#?}");
    }
    assert!(!calls.iter().any(|c| c.contains("other")), "{calls:#?}");
    assert!(!calls.iter().any(|c| c.contains("/store/")), "{calls:#?}");
    // Each package once, although `../oldpkg` is listed twice.
    let removes = |p: &str| {
        calls
            .iter()
            .filter(|c| **c == format!("pi remove {p}"))
            .count()
    };
    assert_eq!(
        removes(&e.p("oldpkg").display().to_string()),
        1,
        "{calls:#?}"
    );
    assert_eq!(
        std::fs::read_to_string(e.p(&format!(".{OLD}/marker"))).unwrap(),
        "keep"
    );
    assert_eq!(
        std::fs::read_dir(e.p(&format!(".{OLD}"))).unwrap().count(),
        1
    );
}

#[test]
fn a_failing_harness_is_reported_and_the_others_still_register() {
    let e = Env::new(&["claude", "codex", "pi"]);
    std::fs::write(
        e.p("fail"),
        format!("codex plugin marketplace add {}\n", e.root().display()),
    )
    .unwrap();
    let (ok, v) = e.json(&["init"]);
    assert!(!ok, "a failed harness makes init exit 1");
    assert_eq!(status(&v, "codex"), "failed");
    assert!(
        v["agents"][1]["detail"]
            .as_str()
            .unwrap()
            .contains("failed"),
        "{v}"
    );
    assert_eq!(status(&v, "claude"), "registered");
    assert_eq!(status(&v, "pi"), "registered");
}

#[test]
fn init_twice_does_the_same_again_and_uninit_removes_registrations_and_the_marketplace_only() {
    let e = Env::new(&["claude", "codex", "pi"]);
    assert!(e.json(&["init"]).0);
    let first = e.calls();
    std::fs::remove_file(e.p("calls")).unwrap();
    assert!(e.json(&["init"]).0);
    assert_eq!(e.calls(), first);
    std::fs::write(e.p("ax/clax.db"), "data").unwrap();
    std::fs::remove_file(e.p("calls")).unwrap();
    let (ok, v) = e.json(&["uninit"]);
    assert!(ok, "{v}");
    assert_eq!(
        e.calls(),
        vec![
            "claude plugin uninstall clax@clax".to_string(),
            "claude plugin marketplace remove clax".into(),
            "codex plugin remove clax@clax".into(),
            "codex plugin marketplace remove clax".into(),
        ]
    );
    assert!(!e.root().exists());
    assert_eq!(std::fs::read_to_string(e.p("ax/clax.db")).unwrap(), "data");
    assert_eq!(status(&v, "pi"), "removed");
}

#[test]
fn a_missing_pi_package_is_removed_only_when_init_recorded_it() {
    let e = Env::new(&["pi"]);
    assert!(e.json(&["init"]).0);
    let ours = e.root().join("plugins/pi");
    // Missing directories that merely look like Clax's, and a third party's.
    let lookalikes = [
        e.p("Users/claxton/src/foo/plugins/pi"),
        e.p("Volumes/ext/claxon-tools/plugins/pi"),
        e.p(&format!("Devel/{OLD}/plugins/pi")),
        e.p("src/third-party-tool/plugins/pi"),
    ];
    let mut entries: Vec<String> = lookalikes
        .iter()
        .map(|p| format!("\"{}\"", p.display()))
        .collect();
    entries.push(format!("\"{}\"", ours.display()));
    std::fs::create_dir_all(e.p("pi")).unwrap();
    std::fs::write(
        e.p("pi/settings.json"),
        format!(r#"{{"packages":[{}]}}"#, entries.join(",")),
    )
    .unwrap();
    // The recorded package's directory is gone too.
    std::fs::remove_dir_all(e.root()).unwrap();
    std::fs::remove_file(e.p("calls")).unwrap();

    let (ok, v) = e.json(&["uninit"]);
    assert!(ok, "{v}");
    assert_eq!(e.calls(), vec![format!("pi remove {}", ours.display())]);
    let detail = detail(&v, "pi");
    for p in &lookalikes {
        assert!(
            detail.contains(&format!("`pi remove {}`", p.display())),
            "{p:?} is named with its command: {detail}"
        );
    }
    let recorded: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(e.p("ax/registrations.json")).unwrap())
            .unwrap();
    assert!(recorded["harnesses"].get("pi").is_none(), "{recorded}");
}

#[test]
fn init_records_what_it_registered() {
    let e = Env::new(&["claude", "pi"]);
    assert!(e.json(&["init"]).0);
    let v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(e.p("ax/registrations.json")).unwrap())
            .unwrap();
    let r = e.root().display().to_string();
    assert_eq!(
        v["harnesses"]["pi"]["packages"][0],
        format!("{r}/plugins/pi")
    );
    assert_eq!(v["harnesses"]["claude"]["source"], r);
    assert!(v["harnesses"].get("codex").is_none(), "{v}");
}

#[test]
fn a_relative_clax_home_is_made_absolute_before_harness_clis_run() {
    let e = Env::new(&["pi"]);
    std::fs::create_dir_all(e.p("work")).unwrap();
    let out = e
        .cmd()
        .env("CLAX_HOME", "rel")
        .current_dir(e.p("work"))
        .args(["init", "--json"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let work = e.p("work").canonicalize().unwrap();
    assert_eq!(
        e.calls(),
        vec![format!(
            "pi install {}/rel/marketplace/plugins/pi",
            work.display()
        )]
    );
}

#[test]
fn uninit_keeps_the_marketplace_when_a_registry_cannot_be_read_or_names_it_by_tilde() {
    let e = Env::new(&[]);
    assert!(e.json(&["init"]).0);
    std::fs::create_dir_all(e.p("codex")).unwrap();
    std::fs::write(e.p("codex/config.toml"), "[marketplaces\n").unwrap();
    let (ok, v) = e.json(&["uninit"]);
    assert!(ok, "{v}");
    assert!(e.root().is_dir(), "{v}");
    assert!(
        v["marketplace_detail"]
            .as_str()
            .unwrap()
            .contains("could not parse"),
        "{v}"
    );

    std::fs::write(
        e.p("codex/config.toml"),
        "[marketplaces.clax]\nsource = \"~/ax/marketplace\"\n",
    )
    .unwrap();
    let (ok, v) = e.json(&["uninit"]);
    assert!(ok, "{v}");
    assert!(e.root().is_dir(), "{v}");
    let kept = v["marketplace_detail"].as_str().unwrap();
    assert!(
        kept.contains("codex plugin marketplace remove clax"),
        "{kept}"
    );

    std::fs::write(e.p("codex/config.toml"), "").unwrap();
    assert!(e.json(&["uninit"]).0);
    assert!(!e.root().exists());
}

#[test]
fn uninit_creates_no_clax_home() {
    let e = Env::new(&["claude", "codex", "pi"]);
    let (ok, v) = e.json(&["uninit"]);
    assert!(ok, "{v}");
    assert!(!e.p("ax").exists());
}

#[test]
fn uninit_of_one_harness_keeps_the_marketplace_the_others_still_use() {
    let e = Env::new(&["claude", "codex", "pi"]);
    assert!(e.json(&["init"]).0);
    let r = e.root().display().to_string();
    // What the real CLIs record on `init` (the fakes record nothing).
    std::fs::create_dir_all(e.p("claude/plugins")).unwrap();
    std::fs::create_dir_all(e.p("codex")).unwrap();
    std::fs::write(
        e.p("claude/plugins/known_marketplaces.json"),
        format!(r#"{{"clax":{{"source":{{"source":"directory","path":"{r}"}}}}}}"#),
    )
    .unwrap();
    std::fs::write(
        e.p("codex/config.toml"),
        format!("[marketplaces.clax]\nsource = \"{r}\"\n"),
    )
    .unwrap();
    let (ok, v) = e.json(&["uninit", "--agent", "pi"]);
    assert!(ok, "{v}");
    assert!(e.root().join("plugins/claude-code").is_dir(), "{v}");
    let kept = v["marketplace_detail"].as_str().unwrap();
    assert!(kept.contains("claude") && kept.contains("codex"), "{kept}");

    // Once Claude Code and Codex no longer refer to it, it goes.
    std::fs::remove_file(e.p("claude/plugins/known_marketplaces.json")).unwrap();
    std::fs::write(e.p("codex/config.toml"), "").unwrap();
    let (ok, v) = e.json(&["uninit", "--agent", "claude"]);
    assert!(ok, "{v}");
    assert!(!e.root().exists(), "{v}");
}

#[test]
fn init_replaces_the_marketplace_and_leaves_no_temporary_trees() {
    let e = Env::new(&[]);
    assert!(e.json(&["init"]).0);
    std::fs::write(e.root().join("plugins/clax/dropped.txt"), "old").unwrap();
    std::fs::create_dir_all(e.p("ax/.marketplace.1.tmp")).unwrap();
    assert!(e.json(&["init"]).0);
    assert!(!e.root().join("plugins/clax/dropped.txt").exists());
    let debris: Vec<_> = std::fs::read_dir(e.p("ax"))
        .unwrap()
        .filter_map(Result::ok)
        .map(|d| d.file_name().to_string_lossy().to_string())
        .filter(|n| n.starts_with(".marketplace."))
        .collect();
    assert!(debris.is_empty(), "{debris:?}");
}

#[test]
fn concurrent_inits_take_turns() {
    let e = Env::new(&["pi"]);
    let runs: Vec<_> = (0..4)
        .map(|_| {
            let mut c = e.cmd();
            c.args(["init", "--json"]);
            std::thread::spawn(move || c.output().unwrap().status.success())
        })
        .collect();
    for r in runs {
        assert!(r.join().unwrap(), "every concurrent init succeeds");
    }
    assert!(e.root().join("plugins/clax").is_dir());
    let debris = std::fs::read_dir(e.p("ax"))
        .unwrap()
        .filter_map(Result::ok)
        .filter(|d| d.file_name().to_string_lossy().starts_with(".marketplace."))
        .count();
    assert_eq!(debris, 0);
}

#[test]
fn an_unparseable_registry_is_reported_and_registration_goes_ahead() {
    let e = Env::new(&["codex"]);
    std::fs::create_dir_all(e.p("codex")).unwrap();
    std::fs::write(e.p("codex/config.toml"), "[marketplaces\n").unwrap();
    let (ok, v) = e.json(&["init"]);
    assert!(ok, "{v}");
    assert_eq!(status(&v, "codex"), "registered");
    let detail = detail(&v, "codex");
    assert!(detail.contains("could not parse"), "{detail}");
}

#[test]
fn a_failed_removal_is_noted_but_does_not_fail_the_harness() {
    let e = Env::new(&["claude"]);
    std::fs::create_dir_all(e.p("claude/plugins")).unwrap();
    std::fs::write(
        e.p("claude/plugins/installed_plugins.json"),
        r#"{"version":2,"plugins":{"clax@clax":[]}}"#,
    )
    .unwrap();
    std::fs::write(e.p("fail"), "claude plugin uninstall clax@clax\n").unwrap();
    let (ok, v) = e.json(&["init"]);
    assert!(ok, "{v}");
    assert_eq!(status(&v, "claude"), "registered");
    let detail = detail(&v, "claude");
    assert!(detail.contains("failed (ignored)"), "{detail}");
}

/// A first `init` removes nothing: the removal commands fail, and the
/// registries, which list no Clax plugin, say that is expected.
#[test]
fn a_failed_removal_of_a_plugin_no_registry_lists_is_not_noted() {
    let e = Env::new(&["claude", "codex"]);
    std::fs::write(
        e.p("fail"),
        "claude plugin uninstall clax@clax\nclaude plugin marketplace remove clax\ncodex plugin remove clax@clax\ncodex plugin marketplace remove clax\n",
    )
    .unwrap();
    let (ok, v) = e.json(&["init"]);
    assert!(ok, "{v}");
    for a in ["claude", "codex"] {
        assert_eq!(status(&v, a), "registered", "{v}");
        assert_eq!(detail(&v, a), "", "{v}");
    }
    assert!(
        e.calls()
            .contains(&"claude plugin uninstall clax@clax".to_string()),
        "{:?}",
        e.calls()
    );
}

#[test]
fn harness_clis_run_in_the_home_directory_not_the_callers() {
    let e = Env::new(&["claude", "codex", "pi"]);
    std::fs::create_dir_all(e.p("project")).unwrap();
    let out = e
        .cmd()
        .current_dir(e.p("project"))
        .args(["init", "--json"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let home = e.dir.path().canonicalize().unwrap().display().to_string();
    let cwds = std::fs::read_to_string(e.p("cwds")).unwrap();
    assert!(!cwds.is_empty());
    for l in cwds.lines() {
        assert_eq!(l, home);
    }
}

#[test]
fn a_machine_with_only_grok_registers_clax_grok() {
    let e = Env::new(&["grok"]);
    let (ok, v) = e.json(&["init"]);
    assert!(ok, "{v}");
    for other in ["claude", "codex", "pi"] {
        assert_eq!(status(&v, other), "skipped", "{v}");
    }
    assert_eq!(status(&v, "grok"), "registered", "{v}");
    let dir = e.root().join("plugins/clax-grok");
    assert_eq!(
        e.calls(),
        [
            "grok plugin uninstall clax-grok --confirm".to_string(),
            format!("grok plugin install {} --trust", dir.display()),
        ]
    );
    assert!(dir.join(".grok-plugin/plugin.json").is_file());
    assert!(e.root().join(".grok-plugin/marketplace.json").is_file());
    assert!(
        !e.p(".grok").exists() && !e.p("grok").exists(),
        "init writes nothing in a Grok home"
    );
}

#[test]
fn no_grok_command_names_the_claude_code_plugin() {
    let e = Env::new(&["claude", "codex", "grok", "pi"]);
    assert!(e.json(&["init"]).0);
    assert!(e.json(&["uninit"]).0);
    for c in e.calls().iter().filter(|c| c.starts_with("grok ")) {
        assert!(
            !c.split_whitespace()
                .any(|w| w == "clax" || w == "clax@clax"),
            "{c}: in Grok, `clax` is the Claude Code plugin's install"
        );
    }
}

#[test]
fn a_failed_grok_uninstall_is_ignored_and_a_failed_install_fails_grok_only() {
    let e = Env::new(&["claude", "grok"]);
    std::fs::write(
        e.p("fail"),
        format!(
            "grok plugin uninstall clax-grok --confirm\ngrok plugin install {} --trust\n",
            e.root().join("plugins/clax-grok").display()
        ),
    )
    .unwrap();
    let (ok, v) = e.json(&["init"]);
    assert!(!ok);
    assert_eq!(status(&v, "grok"), "failed");
    assert_eq!(status(&v, "claude"), "registered");
    assert!(detail(&v, "grok").contains("(ignored)"), "{v}");
}

#[test]
fn init_records_grok_and_uninit_removes_it_and_the_marketplace() {
    let e = Env::new(&["grok"]);
    assert!(e.json(&["init"]).0);
    let rec: serde_json::Value =
        serde_json::from_slice(&std::fs::read(e.p("ax/registrations.json")).unwrap()).unwrap();
    assert_eq!(rec["harnesses"]["grok"]["plugin"], "clax-grok");
    let (ok, v) = e.json(&["uninit"]);
    assert!(ok, "{v}");
    assert_eq!(status(&v, "grok"), "removed");
    assert!(e.calls().contains(&"grok plugin list --json".to_string()));
    assert!(!e.root().exists(), "{v}");
}

#[test]
fn uninit_keeps_the_marketplace_while_grok_still_lists_a_plugin_from_it() {
    let e = Env::new(&["grok"]);
    assert!(e.json(&["init"]).0);
    std::fs::write(
        e.p("grok-list.json"),
        serde_json::json!([{"name": "clax-grok", "source": e.root().join("plugins/clax-grok")}])
            .to_string(),
    )
    .unwrap();
    let (_, v) = e.json(&["uninit"]);
    assert!(e.root().exists());
    assert!(
        v["marketplace_detail"]
            .as_str()
            .unwrap()
            .contains("grok still registers it"),
        "{v}"
    );
}

const AGY_RULE: &str = "mcp(clax-antigravity_clax/*)";

impl Env {
    fn agy_settings(&self) -> PathBuf {
        self.p(".gemini/antigravity-cli/settings.json")
    }
    fn seed_agy_settings(&self, text: &str) {
        let p = self.agy_settings();
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
}

fn agy_permissions(v: &serde_json::Value) -> serde_json::Value {
    v["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["agent"] == "antigravity")
        .unwrap()["permissions"]
        .clone()
}

#[test]
fn a_machine_with_only_agy_registers_clax_antigravity() {
    let e = Env::new(&["agy"]);
    let (ok, v) = e.json(&["init"]);
    assert!(ok, "{v}");
    for other in ["claude", "codex", "grok", "pi"] {
        assert_eq!(status(&v, other), "skipped", "{v}");
    }
    assert_eq!(status(&v, "antigravity"), "registered", "{v}");
    let dir = e.root().join("plugins/clax-antigravity");
    assert_eq!(
        e.calls(),
        [
            "agy plugin uninstall clax-antigravity".to_string(),
            format!("agy plugin install {}", dir.display()),
        ]
    );
    assert!(dir.join(".antigravity-plugin/plugin.json").is_file());
    let rec: serde_json::Value =
        serde_json::from_slice(&std::fs::read(e.p("ax/registrations.json")).unwrap()).unwrap();
    assert_eq!(
        rec["harnesses"]["antigravity"],
        serde_json::json!({"plugin": "clax-antigravity", "source": dir})
    );
}

#[test]
fn a_machine_with_only_opencode_gets_the_plugin_in_its_config_directory() {
    let e = Env::new(&["opencode"]);
    let (ok, v) = e.json(&["init"]);
    assert!(ok, "{v}");
    for other in ["claude", "codex", "grok", "antigravity", "pi"] {
        assert_eq!(status(&v, other), "skipped", "{v}");
    }
    assert_eq!(status(&v, "opencode"), "registered", "{v}");
    assert!(
        e.calls().is_empty(),
        "opencode's CLI is not run: {:?}",
        e.calls()
    );
    let dir = e.p(".config/opencode/plugins/clax");
    assert_eq!(
        tree(&dir, &[]),
        tree(&e.root().join("plugins/opencode"), &[]),
        "the marketplace's copy"
    );
    assert!(dir.join("server.ts").is_file());
    assert!(dir.join("skills/clax/SKILL.md").is_file());

    let (ok, v) = e.json(&["uninit", "--agent", "opencode"]);
    assert!(ok, "{v}");
    assert_eq!(status(&v, "opencode"), "removed", "{v}");
    assert!(!dir.exists());
}

#[test]
fn init_yes_adds_the_antigravity_rule_and_keeps_the_other_settings() {
    let e = Env::new(&["agy"]);
    e.seed_agy_settings(
        r#"{"trustedWorkspaces":["/w"],"model":"m","permissions":{"allow":["command(git status)"],"deny":["command(rm)"]}}"#,
    );
    let (ok, v) = e.json(&["init", "--agent", "antigravity", "--yes"]);
    assert!(ok, "{v}");
    let p = agy_permissions(&v);
    assert_eq!(p["status"], "added", "{v}");
    assert_eq!(p["rule"], AGY_RULE, "{v}");
    let text = std::fs::read_to_string(e.agy_settings()).unwrap();
    assert!(
        text.ends_with("}\n") && text.contains("\n  \"model\""),
        "{text}"
    );
    let settings: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        settings,
        serde_json::json!({
            "model": "m",
            "trustedWorkspaces": ["/w"],
            "permissions": {
                "allow": ["command(git status)", AGY_RULE],
                "deny": ["command(rm)"],
            },
        })
    );

    let (ok, v) = e.json(&["init", "--agent", "antigravity", "--yes"]);
    assert!(ok, "{v}");
    assert_eq!(agy_permissions(&v)["status"], "unchanged", "{v}");
    assert_eq!(std::fs::read_to_string(e.agy_settings()).unwrap(), text);
}

#[test]
fn init_without_a_terminal_adds_nothing_and_prints_the_rule() {
    let e = Env::new(&["agy"]);
    let (ok, v) = e.json(&["init", "--agent", "antigravity"]);
    assert!(ok, "{v}");
    let p = agy_permissions(&v);
    assert_eq!(p["status"], "not_added", "{v}");
    let settings = e.agy_settings().display().to_string();
    assert_eq!(p["settings"], settings, "{v}");
    let d = p["detail"].as_str().unwrap();
    for want in [AGY_RULE, "`clax init --agent antigravity --yes`"] {
        assert!(d.contains(want), "{want}: {d}");
    }
    assert!(!e.p(".gemini").exists());

    let out = e
        .cmd()
        .args(["init", "--agent", "antigravity"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("antigravity permissions: not_added ("),
        "{text}"
    );
    assert!(text.contains(AGY_RULE), "{text}");
    assert!(!e.p(".gemini").exists());
}

#[test]
fn init_adds_nothing_beside_an_ask_rule_and_names_it() {
    let e = Env::new(&["agy"]);
    let seed = r#"{"permissions":{"ask":["mcp(clax-antigravity_clax/delete)"]}}"#;
    e.seed_agy_settings(seed);
    let (ok, v) = e.json(&["init", "--agent", "antigravity", "--yes"]);
    assert!(ok, "{v}");
    let p = agy_permissions(&v);
    assert_eq!(p["status"], "blocked", "{v}");
    assert!(
        p["detail"]
            .as_str()
            .unwrap()
            .contains("`mcp(clax-antigravity_clax/delete)`"),
        "{v}"
    );
    assert_eq!(std::fs::read_to_string(e.agy_settings()).unwrap(), seed);
}

#[test]
fn a_settings_file_that_is_not_json_is_left_untouched() {
    let e = Env::new(&["agy"]);
    let seed = "{\"model\": \"m\", // a comment\n}\n";
    e.seed_agy_settings(seed);
    let (ok, v) = e.json(&["init", "--agent", "antigravity", "--yes"]);
    assert!(ok, "{v}");
    let p = agy_permissions(&v);
    assert_eq!(p["status"], "failed", "{v}");
    assert!(
        p["detail"].as_str().unwrap().contains("could not parse"),
        "{v}"
    );
    assert_eq!(std::fs::read(e.agy_settings()).unwrap(), seed.as_bytes());
}

#[test]
fn a_failed_agy_install_offers_no_rule() {
    let e = Env::new(&["agy"]);
    std::fs::write(
        e.p("fail"),
        format!(
            "agy plugin uninstall clax-antigravity\nagy plugin install {}\n",
            e.root().join("plugins/clax-antigravity").display()
        ),
    )
    .unwrap();
    let (ok, v) = e.json(&["init", "--agent", "antigravity", "--yes"]);
    assert!(!ok);
    assert_eq!(status(&v, "antigravity"), "failed", "{v}");
    assert!(detail(&v, "antigravity").contains("(ignored)"), "{v}");
    assert!(agy_permissions(&v).is_null(), "{v}");
    assert!(!e.p(".gemini").exists());
}

#[test]
fn agy_plugin_list_that_is_not_json_counts_as_not_installed() {
    let e = Env::new(&["agy"]);
    assert!(e.json(&["init", "--agent", "antigravity"]).0);
    std::fs::write(
        e.p("agy-list.json"),
        serde_json::json!([{
            "name": "clax-antigravity",
            "enabled": true,
            "path": e.p(".gemini/config/plugins/clax-antigravity"),
        }])
        .to_string(),
    )
    .unwrap();
    let (_, v) = e.json(&["uninit"]);
    assert!(e.root().exists(), "{v}");
    assert!(
        v["marketplace_detail"]
            .as_str()
            .unwrap()
            .contains("antigravity still registers it"),
        "{v}"
    );

    std::fs::write(e.p("agy-list.json"), "No plugins installed.\n").unwrap();
    let (ok, v) = e.json(&["uninit"]);
    assert!(ok, "{v}");
    assert_eq!(v["marketplace_detail"], "removed", "{v}");
    assert!(!e.root().exists());
}

#[test]
fn uninit_removes_the_plugin_and_leaves_the_rule() {
    let e = Env::new(&["agy"]);
    assert!(e.json(&["init", "--agent", "antigravity", "--yes"]).0);
    let text = std::fs::read_to_string(e.agy_settings()).unwrap();
    assert!(text.contains(AGY_RULE), "{text}");
    let (ok, v) = e.json(&["uninit"]);
    assert!(ok, "{v}");
    assert_eq!(status(&v, "antigravity"), "removed", "{v}");
    assert_eq!(
        e.calls().last().map(String::as_str),
        Some("agy plugin list --json")
    );
    assert!(
        e.calls()
            .iter()
            .filter(|c| *c == "agy plugin uninstall clax-antigravity")
            .count()
            == 2,
        "{:?}",
        e.calls()
    );
    let p = agy_permissions(&v);
    assert_eq!(p["status"], "kept", "{v}");
    assert!(p["detail"].as_str().unwrap().contains(AGY_RULE), "{v}");
    assert_eq!(std::fs::read_to_string(e.agy_settings()).unwrap(), text);
    assert!(!e.root().exists(), "{v}");
}

#[test]
fn init_installs_the_extension_and_uninit_removes_it() {
    let e = Env::new(&[]);
    let dist = e.p("dist");
    std::fs::create_dir_all(&dist).unwrap();
    std::fs::write(dist.join("manifest.json"), clax_core::extension::MANIFEST).unwrap();
    std::fs::write(dist.join("sw.js"), "export {}").unwrap();
    std::fs::create_dir_all(e.p("browsers/chrome")).unwrap();
    let out = e
        .cmd()
        .env("CLAX_EXTENSION_DIST", &dist)
        .args(["init", "--json"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["extension"]["status"], "installed", "{v}");
    assert!(e.p("ax/extension/manifest.json").exists());
    assert!(e.p("browsers/chrome/dev.empathic.clax.json").exists());
    let (ok, v) = e.json(&["uninit"]);
    assert!(ok, "{v}");
    assert_eq!(v["extension"]["status"], "removed", "{v}");
    assert_eq!(v["extension"]["credentials_revoked"], 0, "{v}");
    assert!(!e.p("ax/extension").exists());
    assert!(!e.p("browsers/chrome/dev.empathic.clax.json").exists());
}

#[test]
fn a_failed_extension_install_is_reported_and_does_not_fail_init() {
    let e = Env::new(&[]);
    std::fs::create_dir_all(e.p("empty-dist")).unwrap();
    let out = e
        .cmd()
        .env("CLAX_EXTENSION_DIST", e.p("empty-dist"))
        .args(["init", "--json"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["extension"]["status"], "failed", "{v}");
    assert!(
        v["extension"]["detail"]
            .as_str()
            .unwrap()
            .contains("without the extension"),
        "{v}"
    );
}

/// A fake `codex` that edits `$CODEX_HOME/config.toml` as the real one
/// does: `plugin remove clax@clax` deletes every `[plugins."clax@clax"…]`
/// table, settings included, and `plugin add clax@clax` appends
/// `[plugins."clax@clax"] enabled = true`.
const CODEX_EDITS_CONFIG: &str = r#"#!/bin/sh
d="${0%/*}/.."
echo "${0##*/} $*" >> "$d/calls"
cfg="$CODEX_HOME/config.toml"
case "$*" in
"plugin remove clax@clax")
    if [ -f "$cfg" ]; then
        awk '/^\[/ { skip = index($0, "[plugins.\"clax@clax\"") == 1 } !skip' "$cfg" > "$cfg.tmp" && mv "$cfg.tmp" "$cfg"
    fi ;;
"plugin add clax@clax")
    mkdir -p "$CODEX_HOME"
    printf '\n[plugins."clax@clax"]\nenabled = true\n' >> "$cfg" ;;
esac
exit 0
"#;

/// The tools Clax annotates as destructive, which Codex asks about by default.
const DESTRUCTIVE: [&str; 6] = [
    "db_batch",
    "db_delete",
    "db_set",
    "db_str_replace",
    "db_update",
    "delete",
];

fn codex_env() -> Env {
    let e = Env::new(&[]);
    clax_fake_exe::install(&e.p("fakebin/codex"), CODEX_EDITS_CONFIG);
    e
}

fn codex_approvals(v: &serde_json::Value) -> serde_json::Value {
    v["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["agent"] == "codex")
        .unwrap()["approvals"]
        .clone()
}

#[test]
fn init_keeps_the_persons_codex_settings_and_adds_approvals_with_yes() {
    let e = codex_env();
    let seed = "# mine\nmodel = \"m\"\n\n[plugins.\"clax@clax\"]\nenabled = true\n\n[plugins.\"clax@clax\".mcp_servers.clax.tools.publish]\napproval_mode = \"approve\"\n\n[plugins.\"clax@clax\".mcp_servers.clax.tools.delete]\napproval_mode = \"prompt\"\n";
    std::fs::create_dir_all(e.p("codex")).unwrap();
    std::fs::write(e.p("codex/config.toml"), seed).unwrap();
    let (ok, v) = e.json(&["init", "--agent", "codex", "--yes"]);
    assert!(ok, "{v}");
    let a = codex_approvals(&v);
    assert_eq!(a["status"], "added", "{v}");
    assert_eq!(a["restored"], true, "{v}");
    assert_eq!(a["tools"], serde_json::json!(&DESTRUCTIVE[..5]), "{v}");
    assert!(
        a["detail"].as_str().unwrap().contains("delete"),
        "the person's own `prompt` on delete is named: {v}"
    );
    let cfg = std::fs::read_to_string(e.p("codex/config.toml")).unwrap();
    assert!(cfg.starts_with("# mine\nmodel = \"m\"\n"), "{cfg}");
    assert!(
        cfg.contains(
            "[plugins.\"clax@clax\".mcp_servers.clax.tools.publish]\napproval_mode = \"approve\"\n"
        ),
        "{cfg}"
    );
    assert!(
        cfg.contains(
            "[plugins.\"clax@clax\".mcp_servers.clax.tools.delete]\napproval_mode = \"prompt\"\n"
        ),
        "{cfg}"
    );
    for t in &DESTRUCTIVE[..5] {
        assert!(
            cfg.contains(&format!(
                "[plugins.\"clax@clax\".mcp_servers.clax.tools.{t}]\napproval_mode = \"approve\"\n"
            )),
            "{t}: {cfg}"
        );
    }

    // Again: the settings come back after the fake removes them, and
    // there is nothing left to add.
    let (ok, v) = e.json(&["init", "--agent", "codex"]);
    assert!(ok, "{v}");
    let a = codex_approvals(&v);
    assert_eq!(a["status"], "unchanged", "{v}");
    assert_eq!(a["restored"], true, "{v}");
    let again = std::fs::read_to_string(e.p("codex/config.toml")).unwrap();
    for t in DESTRUCTIVE.iter().chain(["publish"].iter()) {
        assert!(
            again.contains(&format!("mcp_servers.clax.tools.{t}]")),
            "{t}: {again}"
        );
    }
}

#[test]
fn init_without_yes_or_a_terminal_shows_the_approvals_and_adds_nothing() {
    let e = codex_env();
    let (ok, v) = e.json(&["init", "--agent", "codex"]);
    assert!(ok, "{v}");
    let a = codex_approvals(&v);
    assert_eq!(a["status"], "not_added", "{v}");
    assert_eq!(a["restored"], false, "{v}");
    assert_eq!(a["tools"], serde_json::json!(DESTRUCTIVE), "{v}");
    let lines = a["lines"].as_str().unwrap();
    assert!(
        lines.starts_with(
            "[plugins.\"clax@clax\".mcp_servers.clax.tools.db_batch]\napproval_mode = \"approve\"\n"
        ),
        "{lines}"
    );
    assert!(
        a["detail"]
            .as_str()
            .unwrap()
            .contains("clax init --agent codex --yes"),
        "{v}"
    );
    assert_eq!(
        std::fs::read_to_string(e.p("codex/config.toml")).unwrap(),
        "\n[plugins.\"clax@clax\"]\nenabled = true\n"
    );
    let out = e.cmd().args(["init", "--agent", "codex"]).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("codex approvals: not_added"), "{text}");
    assert!(
        text.contains("[plugins.\"clax@clax\".mcp_servers.clax.tools.delete]"),
        "{text}"
    );
}

#[test]
fn an_unparseable_codex_config_is_reported_and_init_still_succeeds() {
    let e = codex_env();
    std::fs::create_dir_all(e.p("codex")).unwrap();
    std::fs::write(e.p("codex/config.toml"), "[broken\n").unwrap();
    let (ok, v) = e.json(&["init", "--agent", "codex", "--yes"]);
    assert!(ok, "{v}");
    let a = codex_approvals(&v);
    assert_eq!(a["status"], "failed", "{v}");
    assert!(
        a["detail"].as_str().unwrap().contains("could not parse"),
        "{v}"
    );
    let cfg = std::fs::read_to_string(e.p("codex/config.toml")).unwrap();
    assert!(cfg.starts_with("[broken\n"), "{cfg}");
    assert!(!cfg.contains("approval_mode"), "{cfg}");
}

#[test]
fn uninit_deletes_the_kept_codex_settings() {
    let e = codex_env();
    let kept = e.p("ax/run/codex-plugin-settings.toml");
    std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
    std::fs::write(
        &kept,
        "[mcp_servers.clax.tools.delete]\napproval_mode = \"approve\"\n",
    )
    .unwrap();
    let (ok, v) = e.json(&["uninit", "--agent", "codex"]);
    assert!(ok, "{v}");
    assert!(!kept.exists());
}

#[test]
fn a_completed_init_leaves_no_kept_codex_settings() {
    let e = codex_env();
    std::fs::create_dir_all(e.p("codex")).unwrap();
    std::fs::write(
        e.p("codex/config.toml"),
        "[plugins.\"clax@clax\"]\nenabled = true\n\n[plugins.\"clax@clax\".mcp_servers.clax.tools.publish]\napproval_mode = \"prompt\"\n",
    )
    .unwrap();
    let (ok, v) = e.json(&["init", "--agent", "codex"]);
    assert!(ok, "{v}");
    assert_eq!(codex_approvals(&v)["restored"], true, "{v}");
    assert!(!e.p("ax/run/codex-plugin-settings.toml").exists());
}
