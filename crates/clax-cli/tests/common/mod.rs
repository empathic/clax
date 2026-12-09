//! Helpers shared by the test binaries.

use assert_cmd::Command;

/// The `clax` the tests run (`clax_fake_exe::clax_bin`): `CLAX_TEST_BIN`,
/// else Cargo's build of it kept by content.
pub fn clax() -> std::path::PathBuf {
    clax_fake_exe::clax_bin(option_env!("CARGO_BIN_EXE_clax"))
}

/// `text` with every mention of the resolved path of [`clax`] written as
/// [`clax`]'s own path. The binary names itself by `std::env::current_exe`,
/// which on Linux resolves symbolic links (Bazel's runfiles are links into
/// its output tree) and on macOS returns the path it was run by; either
/// names the same file. The integration tests use it; `descriptors`, which
/// compiles this module too, does not.
#[allow(dead_code)]
pub fn as_clax(text: &str) -> String {
    let me = clax();
    let resolved = std::fs::canonicalize(&me).unwrap();
    if resolved == me {
        return text.to_string();
    }
    text.replace(&*resolved.to_string_lossy(), &me.to_string_lossy())
}

/// The harness CLIs `clax init` and `clax doctor` look for on PATH.
#[allow(dead_code)]
pub const HARNESSES: [&str; 6] = ["claude", "codex", "grok", "agy", "opencode", "pi"];

/// `/usr/bin:/bin` with each program in `hide` absent. The directories it
/// makes go under `scratch`.
#[allow(dead_code)]
pub fn system_path_without(scratch: &std::path::Path, hide: &[&str]) -> std::ffi::OsString {
    clax_fake_exe::path_without("/usr/bin:/bin", &scratch.join("system-path"), hide)
}

/// `f`'s value once it has one, checked again every 20 ms: the thread's
/// twin of [`clax_testkit::until`], for tests that drive child processes
/// without a runtime. Bounded only by the [`clax_testkit::HANG`] guard, so
/// a load that slows the processes only delays it.
///
/// # Panics
/// Past the [`clax_testkit::HANG`] guard, naming `what`.
#[expect(
    clippy::disallowed_methods,
    reason = "wait_until polls its condition under the HANG guard; nothing is decided by how long it takes"
)]
#[allow(dead_code)]
pub fn wait_until<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    let started = std::time::Instant::now();
    loop {
        if let Some(v) = f() {
            return v;
        }
        let waited = started.elapsed();
        assert!(
            waited < clax_testkit::HANG,
            "{what}: not after {waited:?} (hang guard)"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// A scratch HOME and CLAX_HOME; dropping it stops the daemon started there.
pub struct Env {
    pub dir: tempfile::TempDir,
}
impl Env {
    pub fn new() -> Env {
        Env {
            dir: tempfile::tempdir().unwrap(),
        }
    }
    pub fn cmd(&self) -> Command {
        let mut c = Command::new(crate::common::clax());
        c.env("CLAX_HOME", self.dir.path().join("ax"))
            .env("CLAX_CODEX_BIN", "")
            .env("HOME", self.dir.path());
        // Harness directories default under the temp HOME, never the real ones.
        for var in [
            "CODEX_HOME",
            "CLAUDE_CONFIG_DIR",
            "PI_CODING_AGENT_DIR",
            "CLAUDE_PLUGIN_ROOT",
            "PLUGIN_ROOT",
        ] {
            c.env_remove(var);
        }
        // The CLI by hand, wherever the tests run (an agent's shell sets
        // these): never an agent channel unless a test says so.
        for var in [
            "CLAX_CHANNEL",
            "CLAUDECODE",
            "CODEX_THREAD_ID",
            "CODEX_SANDBOX",
            "CODEX_CI",
            "PI_CODING_AGENT",
            "ANTIGRAVITY_AGENT",
            "ANTIGRAVITY_CONVERSATION_ID",
        ] {
            c.env_remove(var);
        }
        c
    }
    pub fn stop(&self) {
        self.cmd().arg("stop").assert().success();
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = self.cmd().arg("stop").output();
        let info = std::fs::read_to_string(self.dir.path().join("ax/daemon.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
        if let Some(pid) = info.and_then(|v| v["pid"].as_i64()) {
            // Signal 0 probes, SIGTERM ends the leaked test daemon.
            use nix::sys::signal::{Signal, kill};
            let pid = nix::unistd::Pid::from_raw(pid as i32);
            if kill(pid, None).is_ok() {
                let _ = kill(pid, Signal::SIGTERM);
            }
        }
    }
}
