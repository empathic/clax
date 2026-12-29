# Building with Bazel

Clax builds everything with Bazel when Bazel is installed: every `just`
recipe (`ci`, `check`, `test`, `web-test`, `pi-test`, `web-e2e`, `lint`,
`build`, `web`, `dev`, `watch`, `serve`, `install`, the Clax app's
`app-test`, `app-apk`, `app-macos`, …), in every worktree, and CI. The point is the whole experience in the common case: about five
worktrees at once, with a shared cache one of them has already filled. A
new worktree then needs no setup (no `pnpm install`, no web build, no
warm-up step) and no `target/` or `node_modules`: `just ci` and `just test`
work at once, from the cache, and the worktree costs next to no disk until
it edits ("Five worktrees", below, has the numbers).

Cargo, `Cargo.lock`, each `package.json` and each `pnpm-lock.yaml` stay the
source of truth; Bazel's view of them is derived and checked. The native
tools still work: on a machine without Bazel the recipes fall back to them
and say so, the `-native` twins (`just ci-native`, `just test-native`, …)
and plain `cargo`/`pnpm` commands run them on purpose, and the release
workflow uses them.

## Use

Install [Bazelisk](https://github.com/bazelbuild/bazelisk) (`brew install
bazelisk`), which reads `.bazelversion` and fetches that Bazel, and
`ibazel` (`brew install ibazel`) for `just watch`. That is all the setup.

The recipes go through `scripts/run.sh`, which picks the build system by
what is on `PATH`:

| On `PATH` | What runs |
|---|---|
| `bazelisk`, or `bazel` at the version `.bazelversion` names | Bazel, for every recipe: what CI runs |
| Neither (a `bazel` of another version is not used: it would fail far from the cause) | The native tools (`scripts/quality_gates.sh`, `cargo`, `pnpm`), saying so before the task and in its last line |
| Neither Bazel nor the native tools | Nothing: one message names both ways to install |

`CLAX_BUILD` overrides the choice: `bazel` uses Bazel or fails with the
install command; `native` never looks for Bazel (what the `-native` twins
set); `auto` is the default. `scripts/run.sh which` says what `auto` picks,
and `scripts/run.sh --dry-run <task>` prints what a task would run
(`scripts/run.test.sh` tests the choice). CI does not go through
`scripts/run.sh`: its steps call Bazel and each check directly, so a runner
without Bazel fails and never falls back.

In a worktree, use the recipes: no `cargo build`, `cargo test` or
`pnpm install` except through a `-native` twin. Each of those makes a
`target/` or a `node_modules` in the worktree, gigabytes Bazel's shared
cache does not need.

### The dev loop

- `just watch` runs `ibazel run //crates/clax-cli:clax -- serve …`: Bazel
  rebuilds the debug `clax`, which embeds the web UI, and restarts it on any
  Rust or web change; reload the browser after. Measured: about 12 s after a
  web shell edit, 30 s after a clax-core edit, on a loaded machine. Without
  Bazel it is the native watch (cargo-watch and Vite).
- `just dev <harness>` runs the harness with Bazel's debug `clax`
  (`scripts/run.sh bin` builds it and prints its path).
- `just serve`, `just stop`, `just doctor` run that `clax`
  (`scripts/run.sh clax …`).
- `just install` installs Bazel's optimized `clax` (`//crates/clax-cli:clax_opt`)
  as `$CARGO_HOME/bin/clax`, by a rename, then stops the agents' daemon if
  it ran the old one and runs `clax init`. Its `--version` names no commit
  ("Differences from Cargo"). `just install-native` is Cargo's build.

### rust-analyzer

`just rust-project` writes `rust-project.json` (git-ignored) from Bazel with
rules_rust's `gen_rust_project`; rerun it after adding a crate or a
dependency. Point rust-analyzer at it, and its check at Bazel, so the editor
never runs `cargo check` into a `target/`; for VS Code, in
`.vscode/settings.json`:

```json
{
  "rust-analyzer.linkedProjects": ["rust-project.json"],
  "rust-analyzer.check.overrideCommand": [
    "bazelisk", "build", "--@rules_rust//rust/settings:error_format=json", "//crates/..."
  ]
}
```

| Instead of | Run |
|---|---|
| `scripts/quality_gates.sh` | `just ci` (the steps of CI's `bazel` job) |
| `cargo nextest run --workspace` | `just test`, or `bazelisk test --build_tests_only //crates/...` |
| `cargo fmt --check`, `cargo clippy` | `bazelisk build --config=lint //crates/...` and `bazelisk build --config=lint-commands //crates/clax-commands/...` |
| `cargo nextest run -p clax-server -E 'test(shell)'` | `bazelisk test //crates/clax-server:integration --test_arg=shell` |
| `cargo build -p clax-cli` | `bazelisk build //crates/clax-cli:clax` (`bazel-bin/crates/clax-cli/clax`) |
| `pnpm run lint`, `typecheck`, `test` in `web/` | `just web-test`, or `bazelisk test //web:lint //web:typecheck //web:unit` |
| `pnpm run e2e` in `web/` | `just web-e2e` (`//web:e2e_gesture`, `//web:e2e_chrome_overlay`, `//web:e2e_smooth`, `//web:e2e_smooth_pages`, `//web:e2e_smooth_inspect`, `//web:e2e_rest`) |
| `scripts/build-web.sh` | `just web` (copies of Bazel's build into `web/dist` and `web/dist-extension`) |

`--config=lint` (`.bazelrc`) is the format check and clippy together.
`crates/clax-commands` is linted again with `--config=lint-commands`: its own
`clippy.toml`, which Bazel takes only one of per command, with the
`clippy::disallowed_methods` lint that `--config=clippy` allows for the
timing rules (the root `clippy.toml`'s, for test code only: docs/usage.md,
"Developing Clax") turned back on. `just lint` runs both. The recipes hold
off idle sleep on macOS while they run; a plain `bazelisk test` does not
(`caffeinate -i bazelisk test …` does).

## Keeping Bazel in step with Cargo

Most changes need nothing: a new source file, a new module under `tests/`,
a new use of a crate already in a `Cargo.toml`. A change to any
`Cargo.toml` or `Cargo.lock` needs `just bazel-sync`, committed with it.
`scripts/bazel-sync.sh` writes:

- `bazel/workspace.bzl`: each crate's version, targets (`[[test]]`
  included), features, path dependencies and dev-dependencies, its build
  script, and the workspace lints as rustc flags (a dev-dependency that
  turns a workspace crate's features on is refused, not derived);
- `bazel/release_files.bzl`: `scripts/test-release.files` as labels;
- `bazel/wasm/crates.MODULE.bazel` and `bazel/wasm/Cargo.lock`: the specs
  and lockfile of `@crates_wasm`, the hosted Worker's wasm32 crates
  (`bazel/wasm/README.md`);
- `bazel/playwright/browsers.bzl`: the Chromium the locked Playwright runs,
  with checksums (rewritten only when the locked version moves);
- `MODULE.bazel.lock`.

`scripts/bazel-sync.sh --check` (the first step of every Bazel run, and of
CI) writes nothing and fails naming `just bazel-sync` when any of these is
stale. It also fails when `MODULE.bazel`'s Rust version differs from
`rust-toolchain.toml`, a workspace crate has no `BUILD.bazel`, `.bazelrc`
limits jobs or cores, or a third-party crate's features under Bazel differ
from `cargo tree --workspace`'s beyond `NATIVE_EXTRA` in
`scripts/bazel-derive.py`, or one of `@crates_wasm`'s from `cargo tree -p
clax-worker -p clax-do-vfs --target wasm32-unknown-unknown`'s beyond
`WASM_EXTRA`. A merge conflict in a derived file is resolved
by running the sync on the merged manifests. `scripts/bazel-sync.test.sh`
tests the check.

### Patched third-party crates

`clax-bot-js` builds on QuickJS with a patch, through two crates of the
workspace with names of their own, so nothing is patched over crates.io's
crates (no `[patch]`, which a published package would ignore):

- `third_party/clax-rquickjs-sys` is `rquickjs-sys` with
  `third_party/rquickjs-sys.patch` applied; its library is still
  `rquickjs_sys`;
- `third_party/clax-rquickjs-core` is `rquickjs-core`, unchanged but for
  its manifest (it depends on `clax-rquickjs-sys` and keeps no optional
  dependency); its library is still `rquickjs`, so `clax-bot-js` writes
  `use rquickjs::…` as before.

The patch:

- polls the interrupt handler every 100 back-edges and calls instead of
  every 10,000, so a script whose loop body is a few heavy builtin calls
  still meets its CPU budget soon after it runs out;
- makes running out of memory end the script: the error cannot be caught,
  and every later poll interrupts, also when the error itself could not
  be allocated (QuickJS then throws `null`, and rejecting an async
  function with it would `abort()`);
- makes the `Function` constructors compile their source without running
  it, and refuse parameters or a body that close the function (as the
  separate parses of the specification would).

`QuickJs::self_test` checks all three at run time and refuses to run
scripts (`Unavailable`) on an engine without them.

`scripts/vendor-rquickjs.sh` writes both directories: it downloads the
crates from crates.io, checks their SHA-256s, keeps what a native build of
the four platforms reads (the C sources, the bindings for those four
targets), writes their manifests and hand-written `BUILD.bazel` files, and
applies the patch. `--check` (it needs the network) fails when either
directory is not what it would write. To change the patch, edit the copy's
C, regenerate the patch from a pristine copy with `diff -u`, and rerun the
script; to move to a new version, change its `VERSION` and SHA-256s.

The copies are workspace members, which is what lets Bazel build them: a
path dependency outside the workspace would put this checkout's absolute
path into `MODULE.bazel.lock`. As members they have their own
`BUILD.bazel` rather than `cargo_package()` (the workspace's lints are not
theirs), their manifests allow every lint and turn off their own tests
(which need dev-dependencies that are not kept), and their versions are
their own. `scripts/bazel-derive.py` skips them when it compares
third-party features, as it skips the Clax crates. Bazel's `//crates/...`
format, clippy and test passes do not reach them.

They are not on crates.io (`publish = false`). `scripts/crate-package.py`
runs `scripts/check-crate-layers.py --publishable`, which fails while the
`clax` binary reaches a `third_party/` crate or the workspace has a
`[patch]`: a crates.io `clax` with ClaxBot needs the owner to publish the
two crates first.

## Targets

Each crate's `BUILD.bazel` calls `cargo_package()` (`bazel/cargo.bzl`),
which declares, with `<lib>` the library's crate name:

- `<lib>`; no crate has a test-only feature or variant: test support is
  the `clax-testkit` crate, and `scripts/bazel-derive.py` refuses a
  dev-dependency that turns features on;
- `<lib>_lib_test` (unit tests), each binary and its `<bin>_bin_test`,
  and each `[[test]]` under its name (`//crates/clax-cli:descriptors`);
- for the `integration` tests of clax-server, clax-cli and clax-mcp, the
  modules of `tests/integration.rs` dealt into a few targets (six, three
  and two: `//crates/clax-server:integration__1` … `__6`; `split_tests`).
  Each compiles the shared `common` module and its own modules, so the
  groups build and run in parallel and an edit to one test file rebuilds
  one group. More groups would repeat more of what every test binary
  pays (codegen of the dependencies' generics, a link): one target per
  module made a clax-core edit compile eight times as much. The root gates
  each module with `#[cfg(any(not(clax_split), clax_split = "<module>"))]`;
  Cargo sets no `clax_split` and builds them all into one binary, as before;
- for clax-store's unit tests, one test binary run as several targets
  (`split_lib_test`): `//crates/clax-store:clax_store_lib_test` and
  `clax_store_lib_test__2` … `__6`, each given its share of the modules by
  libtest's filters and `--skip`, so that every test runs in exactly one;
  and the same shares again on one connection,
  `clax_store_one_connection_test__1` … `__6`. `//crates/clax-store:all`
  runs them all;
- `build_script` when the crate has one;
- for a crate the hosted Worker builds, `<lib>_wasm` (and, with `cdylib`,
  `<lib>_wasm_shared`): the library for wasm32, its third-party
  dependencies from `@crates_wasm` (`bazel/wasm/README.md`);
- `rust_sources`, for source scans, and `manifest`, the crate's
  `Cargo.toml`, for the layering check.

A BUILD file names only what a crate reads outside `src/`: what it embeds,
what its tests read. `//crates/clax-cli:clax_warm` runs the binary once
("macOS first runs"); `//crates/clax-cli:clax_opt` is the optimized build
(`bazel/opt.bzl`) the perf benchmarks run and `--ci` builds, as the native
checks build the release binary. `//web:dist` (with `dist_extension`,
`dist_extension_test`, `dist_e2e`) is the web build, and `//web:dist_sdk`,
an action of its own, the SDK package; `//web:lint`, `//web:typecheck`,
`//web:unit`, `//web:bundle_size`, `//web:sdk_package`,
`//plugins/pi:typecheck` and `//plugins/pi:test` the web and Pi checks;
`//scripts:*` the script gates. `//crates/clax-worker:bundle` is the
Worker as wrangler deploys it, and `//bazel/wasm:check` builds the crates a
hosted Worker runs for wasm32 with warnings denied (`bazel/wasm/README.md`).
The perf benchmarks
(`//scripts:perf_daemon_full`, `//scripts:perf_clients_full`,
`//web:perf_usable_full`) are `manual`: performance is measured on demand
(`just perf`, which reruns them and prints their numbers) and gates nothing.

A crate whose compile inputs include a generated directory has its
sources placed in `bazel-bin` by rules_rust, so the repository files its
sources include sit there too (the `*_bin` copies in the BUILD files).
`clax-embedded` is the one such crate: it alone embeds the web UI, the
extension and the plugins, so a web edit recompiles it and the binary, not
the daemon. Which crate may depend on which is
`scripts/check-crate-layers.py` (`//scripts:crate_layers`).

## macOS first runs

macOS assesses every new executable on its first run, which can take
seconds on a loaded machine. Bazel makes a new file for `clax` in each
output base, so `warm_binary` (`bazel/warm.bzl`) runs it in an action that
is never taken from any cache (`no-cache`; `no-remote-cache` does not keep
an action out of the disk cache), and every test that runs `clax` depends
on that action's stamp. Once the file is assessed the action costs one
`clax --version`, and its unchanged stamp reruns nothing. Tests then run the same
file through runfiles links. The fake executables keep one store across
tests and runs (`CLAX_FAKE_EXE_DIR`, set by `scripts/lib/bazel-test-flags.sh`
for the recipes; in CI each test's temporary directory). Tests
find `clax` through `clax_fake_exe::clax_bin`, which makes `CLAX_TEST_BIN`
absolute.

## The web side and Pi

`web/` and `plugins/pi/` install with pnpm (`scripts/pnpm-install-stamped.sh`
natively). Under Bazel, rules_js fetches each project's packages from its
lockfile (`@npm_web`, `@npm_pi`) and runs the project's own `package.json`
scripts through `bazel/js/npm_script.mjs` (taken from `../changelist`): in
a private copy of exactly the declared files, so a deleted module or
package is really gone (`scripts/bazel-web.test.sh` checks this). The
packages are not copied: each is linked to its directory in rules_js's
store, which Bazel writes whole, so a run copies the project's own files
and not the tens of thousands in its packages. Inputs
named in `skips` (the warmed `clax`) are read where Bazel put them rather
than copied. `scripts/pnpm-lock-check.py` fails when a `package.json` and
its lockfile disagree. Node is the toolchain `MODULE.bazel` pins (22, as
CI's native job uses); the real-Pi Rust tests get it as `CLAX_TEST_NODE`.

`plugins/opencode/` has a lockfile too (`@npm_opencode`), for its type-check
alone: the plugin imports no package at run time.

## Browser tests

The browser tests and time to usable run on a Chromium pinned by checksum
(`@chromium//:browsers`, `bazel/playwright/repo.bzl`): the build the locked
Playwright would download, laid out as `PLAYWRIGHT_BROWSERS_PATH` expects.
Nothing downloads while a test runs. `web/e2e/bazel-env.ts` makes the paths
Bazel hands the tests absolute. The targets are tagged `no-sandbox`: under
macOS's sandbox the `rest` project ran in 31 minutes instead of one, and
user-activation tests timed out. In CI,
`bazelisk run //web:playwright -- install-deps chromium` installs the
system libraries Chromium needs.

Cases written for every engine (`web/e2e/lockdown.spec.ts`,
`web/e2e/content-security-policy.spec.ts`) skip WebKit and Firefox there, having no
build of them. To run them, install the locked Playwright's builds into a
directory outside the tree and name it with `CLAX_E2E_BROWSERS`, which
takes the place of the pinned Chromium (`web/e2e/bazel-env.ts`):

```
PLAYWRIGHT_BROWSERS_PATH=<dir> bazelisk run //web:playwright -- install chromium webkit firefox
bazelisk test //web:e2e_rest --test_env=CLAX_E2E_BROWSERS=<dir> --test_arg=--retries=0 --test_arg=content-security-policy
```

(An option between `--project rest` and the file filter ends the
project's list.)

## The Clax app

`apps/clax_app` (Flutter, for Android, macOS, iPhone and iPad) builds and tests under
Bazel with [rules_flutter](https://github.com/aran/rules_flutter) (0.0.6)
and [rules_dart](https://github.com/aran/rules_dart) (0.7.3), patched and
extended here (`bazel/flutter/`, `bazel/android/`). rules_flutter was
chosen because it is maintained (a release a week, on Bazel 9 and the
Flutter 3.47.7 the app uses), fetches Flutter, its engines and the pub
packages by checksum, and builds an APK with rules_android rather than
Gradle; it is alpha, so its API may move with a version bump. Nothing
comes from `~/Library` or a `PATH` install but Xcode (rules_apple's, for
macOS) and the two keys below.

| Target (`//apps/clax_app:…`) | What it is | Native twin |
|---|---|---|
| `<dir>_<file>` (one per `test/**/*_test.dart`) | `flutter test` of that file, in a `flutter_tester` of its own; the `*_real_test.dart` ones against the host's embedded core (`//crates/clax-embed:clax_embed_host`) | `flutter test` |
| `dart_analyze` | `flutter analyze`: the app's library, and its tests, integration tests and tools (`:checked_sources`), by `analysis_options.yaml`; any diagnostic fails | `flutter analyze` |
| `prompt_sync`, `version_sync` | the prompt's copies of the contract; pubspec.yaml's version is the one the BUILD file gives the APK and the macOS app | `scripts/sync-app-prompt.sh --check` |
| `apk`, `apk_test` | the release APK for arm64-v8a and x86_64 (`bazel/flutter/android.bzl`), and a check of it against what Gradle makes | `flutter build apk` |
| `macos_app`, `macos_app_test` | `Clax.app` (a zip) with the embedded core as `Contents/Frameworks/libclax_embed.dylib`, signed ad hoc (`bazel/flutter/macos.bzl`), and a check of it; macOS only | `flutter build macos` |
| `ios_app`, `ios_app_sim`, `ios_app_test` | `Clax.app` for iPhone and iPad (an `.ipa`; `manual`) with the core in its own process (`bazel/flutter/ios.bzl`), the simulator build of it (`-c dbg`), and a check of that build: its Info.plist, with pubspec.yaml's version (the iOS form of `:version_sync`), the `.clax` document type and the words of each permission prompt, Flutter's frameworks, each plugin's registration and privacy manifest, the home bundle, the core's four C functions, and every object of the core's static libraries for an iOS no newer than the app's minimum; macOS only | none |
| `ipa_dev`, `ipa_appstore` (manual) | the iOS app signed for a device with the team's development profile, and for TestFlight with its App Store profile (`@clax_apple_signing`); built with `-c opt --ios_multi_cpus=arm64`, never cached | none |
| `macos_about_test` | the About panel's credits (`macos/Runner/About.swift`), an XCTest bundle run by `xcodebuild`; macOS only | none |
| `macos_dialogs_test` | the Mac's menus and alerts (`macos/Runner/NativeDialogs.swift`): items, key equivalents, button order and keys, the suppression button's labels and the armed default, an XCTest bundle run by `xcodebuild`; macOS only | none |
| `integration_<name>` (manual) | `integration_test/<name>_test.dart` in the debug app, run in the logged-in session | `flutter test <file> -d macos` |
| `integration_ios_<name>` (manual) | `integration_test/ios_<name>_test.dart` in a debug iOS app of its own, installed fresh and run on the simulator "Clax iPhone" by `tool/ios-integration-run.sh` (`bazel/flutter/ios.bzl`); macOS only | none |
| `integration_android_<name>` (manual) | `integration_test/android_<name>_test.dart` in a debug APK of its own (arm64, the runner of `apk`), installed fresh and run on the emulator "Clax Pixel" by `tool/android-integration-run.sh` (`bazel/flutter/android.bzl`), which reads the test's result from the log; macOS on Apple silicon only | none |
| `scheme_host_sync` | `macos/Runner/SchemeHost.swift` and `ios/Runner/SchemeHost.swift` are the same file | none |
| `home_bundle`, `home_version_test` | the home app's bundle, `assets/home/home.clax` and `release.json`, packed from `home/` by `pack_home` (compiled by rules_dart) and signed: an asset of `app`, so of the APK and the macOS app; and a check of how its version is chosen | `scripts/build-home-bundle.sh` |
| `//crates/clax-embed:clax_embed_android_arm64`, `:clax_embed_android_x86_64`, `:android_symbols_test` | the embedded core (`crates/clax-embed`) optimized and stripped for each Android CPU with the NDK, as `<abi>/libclax_embed.so` (`bazel/android/embed.bzl`), its segments aligned to 16 KB (`-z max-page-size=16384`), and a check with the NDK's `llvm-nm` and `llvm-readelf` that each exports exactly its four C functions and has every `PT_LOAD` aligned to at least 16 KB | `scripts/build-app-clax.sh android` |
| `//crates/clax-embed:clax_embed_macos`, `:clax_embed_host` | the embedded core as an optimized `libclax_embed.dylib` for the Mac app's `Frameworks` (macOS only), and the same library in the test configuration, which Dart tests load from `CLAX_EMBED_LIB` | `scripts/build-app-clax.sh macos` |
| `//crates/clax-embed:clax_embed_ios_c`, `:ios_build_test` | the embedded core as a static library for iOS, optimized in the app's configuration, with its C header and its four C functions kept and exported from the runner (`-exported_symbol`), and a check that it builds for iPhone and the simulator with every object for an iOS no newer than `--ios_minimum_os` (`bazel/apple/ios_rust.bzl`); macOS only | none |

Everything but the integration tests is in `just ci` (`tests(//...)`).
The integration tests open the app's window and take minutes each, so
`just app-integration` runs them on demand (`--ios` the simulator ones,
`--android` the emulator ones).

**The Android integration tests** run on an emulator Bazel fetches, never
on a plugged-in phone. `scripts/app-android-emulator.sh` (a dry run
without `--i-know-what-i-am-doing`; `//scripts:app_android_emulator_test`
tests it on stubs) makes the AVD "Clax Pixel" (android-36, Google APIs,
arm64-v8a) under `target/android-avd/` by writing its `config.ini` and
`.ini` (no `avdmanager`), links the pinned SDK parts into
`target/android-sdk/`, and keeps the emulator's and adb's home in
`target/android-home/`, so nothing reaches `~/.android`. `--start` boots
it headless (`--window` to look at it) and read-only (`-read-only`: what
the device writes goes to temporary files the emulator drops when it
exits) on the first free even port from 5554 and prints
`serial=emulator-<port> pid=<pid>`; a `--start` that ends before the
device has booted (a failed boot, an interrupt, a signal) stops the
emulator and its adb server first. `--stop <pid>` ends only an emulator
it started, by `adb emu kill`, then the PID: it knows its emulator by the
PID with the start time and command it recorded, so a PID the system has
given to another process since is never reported or stopped. Every adb
call names the emulator's serial and goes to an adb server of its own on
the emulator's port + 10000, never the one on 5037 a phone is attached
to. The system image is not unpacked per worktree: Bazel's repository
contents cache keeps it once per user
(`~/Library/Caches/bazel/_bazel_<user>/cache/repos/v1/contents`, 4.3 GB
unpacked, beside its 1.9 GB zip in the content-addressable cache), and
each output base links it. Per worktree, `target/android-avd/` holds the
AVD's small files (about 32 MB after a run); `--clean` removes it and
`target/android-home/`. It boots in about 30 s on an M-series Mac.

**What is fetched, and from where (`MODULE.bazel`).**

- Flutter 3.47.7 and its engines (`flutter.toolchain`), and every package
  of `apps/clax_app/pubspec.lock` by its pub.dev checksum (`flutter.pub`,
  the `@clax_app_pub` hub). Bazel never writes the lockfile:
  `bazelisk run @rules_flutter//flutter:pub -- get --directory apps/clax_app`
  resolves it with the pinned Flutter.
- The NDK r28c (`rules_android_ndk`, patched by
  `bazel/android/rules_android_ndk.patch` to fetch a pinned archive and to
  keep its C++ runtime archives apart from the static libc, which rules_rust
  would otherwise link), and the Rust standard library for
  `aarch64-linux-android` and `x86_64-linux-android`; crate_universe
  resolves the crates for those triples too. The NDK repository has the
  tools of the host that fetched it alone
  (`toolchains/llvm/prebuilt/<host>`), and `bazel query` loads every
  branch of a `select()`, so no BUILD file names that directory: a tool
  comes from the Android C++ toolchain, as `bazel/android/ndk_nm.bzl`
  takes its `nm`, and `bazel query 'deps(//...)'` loads on every host.
- The Rust standard library for `aarch64-apple-ios` and
  `aarch64-apple-ios-sim`, and `apple_support`'s platforms and C toolchain
  (Xcode's). `.bazelrc`'s `--ios_minimum_os=17.0` is the one minimum: the
  C toolchain compiles for it, and `bazel/apple/ios_rust.bzl` passes it to
  rustc as `IPHONEOS_DEPLOYMENT_TARGET`. The web builds a library for iOS
  embeds are built for the host, as for Android (`bazel/dirs.bzl`).
- The Rust toolchain (`rules_rust`, patched by `bazel/rules_rust.patch`
  so that `rust.toolchain`'s `strip_level` reaches the toolchains; without
  the patch it is dropped). rustc strips in no compilation mode: on Apple
  targets its strip is `rust-objcopy` run after the link, which can leave
  the symbol string table 4-byte aligned, and macOS 27's dyld loads no
  such library (`mis-aligned LINKEDIT string pool`), proc macros
  included. `-c opt` has no debug information of its own, so the strip
  would remove only the standard library's debug map (69 KB of the
  embedded core's 56 MB).
- `rules_apple`, patched by `bazel/apple/rules_apple.patch` to build its
  Python tools without generated `__init__.py` files (rules_python's
  `explicit_init_py`), which rules_python otherwise warns about once per
  tool on every analysis.
- The Android SDK's build tools 36.0.0, platform android-36 and platform
  tools (`rules_android`, patched by `bazel/android/rules_android.patch` to
  fetch pinned archives instead of reading `ANDROID_HOME`).
- The Android emulator (37.2.12, the stable one for macOS on Apple
  silicon) and the android-36 Google APIs arm64-v8a system image
  (`@android_emulator`, `@android_system_image`), which only the Android
  integration tests fetch.
- A JDK (rules_java's remote JDKs: 21 for the app's Java, 25 for the tools),
  the Go toolchain rules_android builds its tools with, and the Maven
  libraries the plugins' Gradle builds name, pinned in
  `bazel/android/maven_install.json`.
- CwlCatchException, the Swift package speech_to_text's Apple code needs
  (`bazel/flutter/third_party`, added to it by the overlay in
  `bazel/flutter/plugin_overlays/speech_to_text`).
- webview_flutter_wkwebview's Apple sources with two patches
  (`bazel/flutter/plugin_overlays/webview_flutter_wkwebview/3/`, applied
  in order by that overlay): `configuration-hook.patch` lets the runner
  set its `clax` scheme handler on each WebView's configuration before
  the view exists, and `navigation-delegate-hook.patch` lets it keep its
  navigation proxy in front of every navigation delegate Dart sets. The
  native builds get the same patches from `scripts/patch-pub.sh` (which
  `just app-macos-dev` and the `-native` recipes run), which applies them
  to the package in a pub cache of the checkout's own,
  `apps/clax_app/build-native/pub-cache`.

Three inputs are this machine's, not pinned: the Android debug key
(`~/.android/debug.keystore`, `bazel/android/debug_keystore.bzl`; without
one, rules_android's own signs the APK, which then does not install over
an APK signed on a developer's machine); the home app's release
(`bazel/flutter/home_release.bzl`, the `@clax_home_release` repository):
its signing key, `~/.config/clax/home-bundle/key`, and the ledger of the
versions this machine gave the home bundle, `releases` beside it; and the
iOS app's signing inputs (`bazel/apple/signing.bzl`, the
`@clax_apple_signing` repository): the team ID, the two provisioning
profiles and the App Store Connect API key in `~/.config/clax/apple/`
(`docs/usage.md`, "Signing for a device and TestFlight"). Only `ipa_dev`
and `ipa_appstore` use them, built here and never cached (`no-remote`,
`no-cache`); without them those two stop, naming each missing file, and
everything else builds.

**The home bundle's version** is chosen at each build, with nothing to
bump or commit: `apps/clax_app/tool/home-version.sh` takes a SHA-256 over
`home/` and `assets/kit/` and keeps the ledger's last version while the
sources have its digest, else records the next one (above
`home/manifest.json`'s `version` too). So an APK or macOS app whose home
sources changed carries a higher version than any earlier build on this
machine, and the installed app updates its home app from it (the trust
rules, `lib/bundle/trust.dart`); a rebuild of the same sources gives the
same version and the same bytes. The release is `<release>.<version>`
(`release` in the manifest names the series). `@clax_home_release` is a
`local` repository that watches the sources, the key and the ledger, so
it is evaluated again when one changes, a build in another checkout
included; the bundle is built locally (`no-remote`). Without the key, on
a machine with no ledger (CI), the bundle is signed by the development key
(`tool/home-dev.key`, whose seed is public) on the development lineage
(`dev_lineage`): a separate app to an install of the released home app,
which never updates from it. A machine with a ledger and no key stops,
naming the key's path. Keep `~/.config/clax/home-bundle` backed up: a lost
key means a new lineage, and a lost ledger means the versions start again
from the manifest's, below what installs have (raise `version` in
`home/manifest.json` past the last one shipped).

**rules_flutter's patches** (`bazel/flutter/rules_flutter.patch`), each
small enough to offer upstream: an app's assets are keyed by their path in
the app's package, not the workspace, so an app below the root
(`apps/clax_app`) finds `assets/kit/…`; a plugin gets the Android code of
its pub dependencies (image_picker_android needs
flutter_plugin_android_lifecycle's) and every Maven coordinate its Gradle
build names, not only those rules_flutter lists; `integration_test`
comes from the Flutter SDK as `flutter_test` does; and each pub package's
LICENSE, and the engine's, are exported (the hub's `<package>__license`).

**The licences page.** `flutter build` puts every pub package's licence and
the engine's into the bundle's NOTICES.Z; rules_flutter writes only the
`license_files` it is given. `//apps/clax_app:notices`
(`bazel/flutter/notices.bzl`) writes them in the form `LicenseRegistry`
reads: the pub packages of `APP_PUB_PACKAGES`, which must be exactly those
the app's Dart code reaches (`:notices_pub_test` names any it gains or
loses), the engine's, and the licence files of the Rust crates linked into the embedded
core. The APK's and the macOS app's checks look for it; the Maven and
Swift libraries' notices are not in it.

**How the APK is assembled.** rules_flutter's `flutter_android_app` builds
one ABI and compiles the runner's Kotlin without the app's resources, so
`flutter_fat_apk` (`bazel/flutter/android.bzl`) composes its lower-level
rules: per ABI the AOT `libapp.so` (`flutter_android_bundle`) and
`libflutter.so`, the engine's classes once, `libclax_embed.so` for each ABI,
the runner's Kotlin with `res/` under its namespace (`dev.empathic.clax_app`),
the plugin registrant, every plugin's Android code, and the manifest with
the plugins' permissions merged in and its relative class names made
absolute (Gradle resolves them against the namespace before it renames the
package to the application ID, `dev.empathic.clax`). `release_apk` builds
it with `-c opt` (not debuggable, the AOT snapshot stripped) and without
the desugared JDK library (the app's minSdk, 29, has the APIs it backports,
and Gradle's L8 shrinks it away), and `.bazelrc`'s
`--experimental_android_compress_java_resources` compresses the native
libraries, which the platform extracts at install (the manifest leaves
`extractNativeLibs` unset). Gradle's APK differs there: AGP stores them
uncompressed and page-aligned and sets `extractNativeLibs="false"`. R8 shrinks the
code with AGP's optimized defaults (`bazel/android/proguard-android-optimize.txt`),
Flutter's rules (`bazel/flutter/flutter_proguard_rules.pro`, copied from
Flutter's Gradle plugin) and each plugin's and library's own, and the
resources with `shrink_resources`. Gradle is not run at all. Against
Gradle's APK (`aapt2 dump badging` and the file list, as `:apk_test`
checks): the same package, versions, SDK levels, permissions, launcher
activity, native libraries and debug signature, and one dex of 1.24 MB
against Gradle's 1.22 MB; it differs in what AGP adds or strips beyond
that: no baseline profile, Kotlin's `.knm` metadata files left in, and the
`.qual` files under `assets/` left out.

**The macOS app** is rules_flutter's `flutter_macos_app` (rules_apple),
named `clax_app` as Xcode's PRODUCT_NAME, with Runner's entitlements and
pubspec.yaml's version, and the embedded core as
`Contents/Frameworks/libclax_embed.dylib`, signed ad hoc without
entitlements by `macos_dylib`, as the Xcode build's "Embed core" phase
signs it; the app loads it into its own process.
It is ad hoc signed throughout; a Developer ID identity is a native-build
concern (`macos/Runner/Configs/AppInfo.xcconfig`, `Signing.xcconfig`).

**The iOS app** is rules_flutter's `flutter_ios_app` (rules_apple) for
iPhone and iPad from iOS 17.0, bundle ID `dev.empathic.clax`
(`IOS_BUNDLE_ID` in `bazel/flutter/ios.bzl`), with pubspec.yaml's version.
There is no Xcode project: `ios/Runner/` holds rules_flutter's runner
templates (`AppDelegate.swift`, `SceneDelegate.swift`, `Info.plist`, the
storyboards) and the app's own Swift, every `ios/Runner/*.swift` compiled
into the runner. The core is `crates/clax-embed`, a static library built
`-c opt` in the app's configuration and linked into the runner
(`//crates/clax-embed:clax_embed_ios_c`) with its four C functions
exported, which Dart calls by FFI through `DynamicLibrary.process()`; no
Swift module calls them. `ios/Runner/NativeChannel.swift` answers the
core's home (`coreHome`) and its backup exclusions (`excludeFromBackup`)
on `dev.empathic.clax/native`. The WebViews load from the app's scheme,
not over HTTP, so App Transport Security keeps its defaults
(`ios/Runner/Info.plist` has no exception, which `:ios_app_test`
checks). A simulator app builds
only in debug (`bazelisk build //apps/clax_app:ios_app -c dbg`); a device
build is `ipa_dev` or `ipa_appstore`, signed with the team's profile
(`bazel/apple/signing.bzl`).

**The tests** are built against what they import. `@clax_app_dart_graph`
(`bazel/flutter/dart_graph.bzl`) reads the imports of the app's Dart files
when the package loads, with `bazel/flutter/dart_graph.py`, and gives
`apps/clax_app/BUILD.bazel` a `flutter_library` per Dart library of `lib/`
(`lib_<path>`: a file, or the files of an import cycle) that depends on the
libraries and pub packages it imports, and the test files in suites
(`SUITES`). So `bazel query rdeps` from a changed file, and
`just test-affected`, reach only the suites that import it, directly or
through a test-support file, and an import needs no BUILD edit. A suite
is compiled once (`tests_<name>_all`, `manual`; `bazel/flutter/tests.bzl`):
a `.dill` carries Flutter and the part of the app its files reach, 60 to
90 MB, and one per file made 7.6 GB of them. The `*_real_test.dart` files
are a suite of their own; the others are merged, closest import sets
first, into fifteen (`SUITE_COUNT` in `dart_graph.py`), so a change also
runs the other tests of the suites it reaches. `python3
bazel/flutter/dart_graph.py apps/clax_app --report` prints the folders'
import graph, its cycles and the suites. Each file still runs in its own
`flutter_tester`, as under `flutter test`: the suite's entry point runs
the file `CLAX_TEST_FILE` names, so no file sees what another left in a
global (the test binding's HTTP override is one). They run `flutter_tester` as `flutter test` does, with
`UNIT_TEST_ASSETS` and `APP_NAME` set as it sets them (so assets load
within a test's fake time). A test finds the app's files and its scratch
directory through `test/support/paths.dart`, the same under `flutter test`
(run in `apps/clax_app`) and Bazel (run in the runfiles tree). An
integration test runs in the debug app
(`debug_app`, `-c dbg`: JIT, Runner's `#if DEBUG` test-input channel,
`DebugProfile.entitlements`), whose entry point (`integration_main`) runs
the test and exits with its result.

### Maintaining it

- **Flutter.** Change `flutter.toolchain(flutter_version = …)` in
  `MODULE.bazel` to a version rules_flutter knows (its release notes say
  which; a newer one may need a newer rules_flutter), resolve the lockfile
  with the new Flutter (above), and run `just app-test`. Each patch under
  `bazel/flutter/` must still apply: a failure names the file; regenerate
  the patch against the new release's sources. The Dart SDK of rules_dart
  (`dart.toolchain` in rules_dart's module) must match Flutter's.
- **A pub package.** `flutter pub add` (or edit `pubspec.yaml`) and resolve
  the lock as above; add the package to `:clax_app`'s `deps`. A plugin
  whose Android build names a Maven coordinate not yet pinned fails naming
  `@rules_android_maven//:<group>_<artifact>`: add it with its version to
  `maven.install` in `MODULE.bazel`, then
  `REPIN=1 bazelisk run @rules_android_maven//:pin`. A plugin whose
  Apple code needs a Swift package, or whose Android build compiles C with
  CMake, needs an overlay in `bazel/flutter/plugin_overlays/<package>/<major>/`
  (a copy of the BUILD file rules_flutter generates, with the
  dependency added; see the speech_to_text one, and its `android/` half,
  which an overlay must carry too).
- **The NDK and the SDK.** Each archive is a URL and a SHA-256 in
  `MODULE.bazel` (`android_ndk.configure`, `android_sdk.configure`; the
  SDK's in `<directory> <archive's top directory> <host> <url> <sha256>`
  lines, from Google's `repository2-3.xml`): replace both
  (`curl -sL <url> | shasum -a 256`). The NDK's API level (29) is the app's
  `minSdk`. The platform's version is also `targetSdkVersion` in the APK's
  `manifest_values`.
- **The JDKs** are rules_java's remote JDKs, named in `.bazelrc`
  (`--java_runtime_version`, `--tool_java_runtime_version`); the Kotlin
  toolchain's `jvm_target` is in `bazel/android/BUILD.bazel`.
- **AGP and Gradle** are not used; `android/app/build.gradle.kts` stays the
  native build's, and what it sets that the APK must match (application ID,
  namespace, SDK levels, ABIs, desugaring, extracted native libraries,
  signing) is set again in `apps/clax_app/BUILD.bazel` and checked by
  `:apk_test`. Change both together.
- **The app's version.** `VERSION_NAME` and `VERSION_CODE` in
  `apps/clax_app/BUILD.bazel` with `pubspec.yaml`'s `version`
  (`:version_sync` fails until they agree).

## Run outside Bazel

CI's `bazel` job runs these as they are, each a step of its own, because
each reads git, runs `just` or `cargo`, writes into the checkout, or runs
Bazel itself: `scripts/bazel-sync.sh --check` (cargo, first),
`scripts/check-no-hard-links.sh` and
`scripts/check-pipefail-pipes.sh` over the tracked files (their own tests
are Bazel tests) with the quick checks, and after the tests
`scripts/test-plugins.sh` (`git grep` over the tree) and
`scripts/test-dev.sh` (runs `just`). They run on every run: nothing keys
them. What a check lacks in the sandbox it takes as an input where it can:
the newest release tag reaches `//scripts:plugins_pin` through `.bazelrc`'s
workspace status (`scripts/workspace-status.sh`, a stable key), so the pin
check reruns only when the tag or the pin changes, and
`//scripts:extension_signing` gets Bazel's Node. `scripts/bazel-sync.test.sh` and
`scripts/bazel-web.test.sh` test Bazel's setup, not the code, and run in
their own workflow (`bazel-setup.yml`) only when a pull request or push
changes what they test (its `paths`: the Cargo, Bazel and package
manifests and Bazel's own files); run them by hand when changing those.
Tests that
need a real harness CLI, a model or credentials (`scripts/verify-harnesses.sh`
against real harnesses, the smoke scripts) stay native and manual, as
before.

## Gate for gate

What each gate of `scripts/quality_gates.sh` is in CI's `bazel` job.
Performance gates nothing in either (`just perf` measures on demand).

| `quality_gates.sh` gate | Under Bazel (`--ci`) |
|---|---|
| web pnpm install, pi pnpm install, opencode pnpm install | `//scripts:pnpm_lock_check` (`scripts/pnpm-lock-check.py`, the Worker's lockfile too); rules_js installs from each lockfile |
| web build | `//web:dist`, `//web:dist_extension` (inputs of the tests and the binaries that embed them) |
| web sdk build | `//web:dist_sdk` (its own action, an input of `//web:sdk_package` and `//web:bundle_size`) |
| web unit | `//web:unit` |
| web bundle size | `//web:bundle_size` |
| web sdk package | `//web:sdk_package` |
| web lint | `//web:lint` |
| web typecheck | `//web:typecheck` |
| pi extension | `//plugins/pi:typecheck`, `//plugins/pi:test` |
| opencode plugin | `//plugins/opencode:typecheck`, `//plugins/opencode:test` |
| playwright browser, web e2e | `//web:e2e_gesture`, `//web:e2e_chrome_overlay`, `//web:e2e_smooth`, `//web:e2e_smooth_pages`, `//web:e2e_smooth_inspect`, `//web:e2e_rest` (Chromium from `@chromium//:browsers`) |
| build clax, build tests | `bazel build --config=lint //crates/...`, and the tests' builds in the one `bazel test` |
| cargo nextest (or cargo test) | every Rust test target under `//crates/...`, the integration tests in a few targets per crate |
| cargo fmt --check | `--config=fmt` (in `--config=lint`) over `//crates/...` |
| cargo clippy | `--config=clippy` over `//crates/...`: each library, binary and test target, the timing rules in test code only; `crates/clax-commands` again with its own `clippy.toml` and its disallowed methods errors |
| release build | `//crates/clax-cli:clax_opt` |
| justfile | `//scripts:justfile`, with `just` pinned in `MODULE.bazel` (`//bazel/tools`) |
| release scripts | `//scripts:release` |
| release command | `//scripts:release_script` |
| SDK release command | `//scripts:release_sdk` |
| version bump | `//scripts:version_bump` |
| release current | `//scripts:release_current` |
| prod GitHub setup | `//scripts:setup_prod_github` |
| tool hook gate | `//scripts:tool_hook` |
| extension signing | `//scripts:extension_signing` |
| stable bin | `//scripts:stable_bin` |
| checkout lock | `//scripts:checkout_lock` |
| fake exe | `//scripts:fake_exe` |
| release installer | `//scripts:installer` |
| dev scripts | `scripts/test-dev.sh`, outside Bazel |
| plugins | `scripts/test-plugins.sh`, outside Bazel |
| plugin wrapper | `//scripts:plugin_wrapper` |
| comment loop | `//scripts:comment_loop` |
| worker cargo fmt, worker cargo test, worker cargo clippy | the workspace's format check, clippy and `//crates/clax-worker/...`'s Rust tests |
| worker pnpm install | `@npm_worker`, from `crates/clax-worker/pnpm-lock.yaml` |
| worker deploy config | `//crates/clax-worker:deploy_config_test` |
| worker wasm | `//crates/clax-worker:bundle` and, under `wrangler dev --local`, `:wasm_test`, `:sandbox_test`, `:bot_test`, `:feedback_test` and `:per_clax_test` |
| worker e2e, worker hosted e2e | `//crates/clax-worker:e2e`, `:e2e_hosted` |
| wasm32 check | `//bazel/wasm:check` (`just check-wasm`; `just check-wasm-native` runs `scripts/check-wasm.sh`) |
| no unsafe code | `//scripts:no_unsafe` |
| no process launch on iOS | `//scripts:ios_spawns` (`scripts/check-ios-spawns.sh` against `scripts/ios-spawns.allow`), and the check's own test `//scripts:ios_spawns_test` |
| crate layers | `//scripts:crate_layers` |
| no hard links | `//scripts:no_hard_links` (the check's own test), and `scripts/check-no-hard-links.sh` over the tracked files outside Bazel |
| pipefail pipes | `//scripts:pipefail_pipes`, and `scripts/check-pipefail-pipes.sh` over the tracked files outside Bazel |
| app (flutter analyze + test) | `//apps/clax_app:dart_analyze` and the test files' targets, with `:prompt_sync`, `:version_sync`, `:apk_test`, `:macos_app_test` and `:ios_app_test` ("The Clax app") |
| build app clax | `//scripts:build_app_clax` (the native script's dry runs) |

Bazel adds: `scripts/bazel-sync.sh --check` first, `//scripts:bazel_gc`,
`//scripts:run_choice`, `//bazel/js:scratch_test`,
`scripts/bazel-sync.test.sh` and `scripts/bazel-web.test.sh`.

The hard-link rule covers the links Clax's own files make, not those of the
tools it runs. The owner's ruling of 2026-10-16: "Hard links that we create are banned, not those created by well tested tools". So `--ci` no longer
scans Bazel's output base or the disk cache for files with more than one
link; the source and rule scans (`scripts/check-no-hard-links.sh`) stay.

## CPU and memory

Bazel runs as many actions as there are cores. Rust tests run four libtest
threads each (`RUST_TEST_THREADS=4`) and declare it (`cpu:4`, in
`bazel/cargo.bzl`); the browser projects take eight workers each and
declare it (`cpu:8`). The perf benchmarks are `exclusive`:
Bazel runs them one at a time with nothing beside them. To hold builds
back on a shared machine, copy `user.bazelrc.example` to `user.bazelrc`.

## CI

Every workflow job runs on a [Blacksmith](https://docs.blacksmith.sh) runner
but two that GitHub's must run: `publish-pi.yml` (npm's trusted publishing
and provenance accept only GitHub-hosted runners) and `release.yml`'s
`x86_64-apple-darwin` build (Blacksmith has no Intel Mac).
`.github/actionlint.yaml` names Blacksmith's runner labels for `actionlint`.

**The jobs.** `ci.yml`'s `bazel` job (16 cores) calls Bazel directly, a
step per check, with `.bazelrc`'s configs (`--config=ci` on every command,
from `.github/actions/setup-bazel`): the sync check; then the quick checks
(`bazel build --config=lint //crates/...`, clax-commands with
`--config=lint-commands`, `bazel test --config=lint //web:lint
//scripts:pnpm_lock_check`, the justfile, hard-link and pipefail checks),
which all run and stop the job before the tests on a failure, so a broken
lint fails in minutes; then `bazel test --config=lint //...`, every test
that is not `manual`, the script gates and the hosted Worker's builds and
checks among them (`bazel/wasm/README.md`); then the checks outside Bazel.
Bazel's exit status is the step's. `bazel-setup.yml` tests Bazel's setup
when a change touches it ("Run outside Bazel"). `perf-log` runs the perf benchmarks after
every green push to main and appends a record to the `perf-log` branch
(`docs/usage.md`, "Developing Clax"); it gates nothing. It runs what the
sticky disk holds, so it has no write token: `perf-log-publish`, the only
job with write access, appends its record from a fresh checkout that runs
nothing the disk built. It runs on 4 cores, as GitHub's runner had; its records
before 2026-10-21 come from GitHub's runners and are not comparable with
later ones. The native gates stay a manual workflow (`native-check.yml`).
A newer push to a pull request cancels that pull request's older `ci` run;
a push to main or prod is never cancelled.

**What a run shows.** Bazel's own accounts, set in `.bazelrc`'s `test:ci`.
Its test summary gives each target a line, `(cached)` when Bazel did not
run it, with its status and seconds, in its step's log; each step's time
is GitHub's. Each `bazel test` also writes `bazel-ci-reports/events.json`, the build event
file (every target the command tested, its status, whether it ran or a
local or remote cache served it, its seconds, its test.xml), and
`bazel-ci-reports/command.profile.gz`, its profile; the last command's
stay. The `bazel-test-reports` artifact, kept on every run for 14 days,
holds those two and the reports of the targets the build event file names:
each one's test.xml, and every output of one that did not pass.
`bazel-testlogs` itself is on the sticky disk and holds every earlier
run's reports too, so a run stopped before its tests would otherwise show
hundreds of passing test.xml it never ran.

**What persists between runs** is a Blacksmith sticky disk, mounted at
`~/.cache/bazel-ci` by `.github/actions/setup-bazel` (the pattern of
`../changelist`). It holds Bazel's output base (every built output, every
passing test's result, the unpacked toolchains, crates, npm packages and
Chromium), Bazel's downloads (`--repository_cache`) and Bazelisk's Bazel.
A run is an incremental build on top of main's last one. `--config=ci`
(`.bazelrc`) turns the disk cache off, which would store every output a
second time, and fails on a stale lockfile.

**Network in CI.** Fetching is a step of its own ("Fetch every repository":
`bazel build --nobuild --config=lint //... //web:playwright`, analysis
with nothing run), before anything builds; every repository it brings is
pinned (`MODULE.bazel.lock`, `--lockfile_mode=error`). After it, a
sandboxed build or test action has no network (`build:ci
--sandbox_default_allow_network=false`) apart from loopback, where the
script gates' fake servers listen on 127.0.0.1. A target that must reach
out takes the `requires-network` tag; none does today. Actions outside the
sandbox keep the network, so each opt-out says why:
the browser tests (`//web:e2e_*`, `//crates/clax-worker:e2e*`, the reel
and `//web:perf_usable_full`) run Chromium outside it for speed (see
"Browser tests"); the perf benchmarks (`//scripts:perf_*_full`) to measure
without the sandbox's overhead; the app's integration tests and
`//bazel/apple:signing_test` because they drive the simulator, the
emulator or the keychain; `//crates/clax-worker:e2e_upgrade` (`local`)
because it reads an older Worker from outside the workspace. Of these only
`//web:e2e_*` (but `shots`), `//crates/clax-worker:e2e` and `:e2e_hosted`
run in `//...`. A repository rule with `local = True` runs at fetch time
and is not an action. There is no remote cache: the sticky disk is the
cache, and the flag does not touch it.

**Keys.** The disk's key is the repository, the name `bazel` and
`.bazelversion`. It holds no commit, branch or lockfile hash: the output base
invalidates exactly what a change makes stale. A new Bazel version starts a
new disk.

**Who writes it.** Each job mounts its own clone of the last committed
disk. Only a push to main commits its clone, and only if every step of the
job succeeded: the sticky disk action discards it after a failed, cancelled
or timed-out step. Pull requests read main's state and their writes are
discarded, so no branch's code reaches what main builds from (turn on
Blacksmith's branch protection for sticky disks too, so that holds for a
workflow edited in a pull request). When the `bazel` job fails on a push to
main, `bazel-seed` builds the same targets on the same disk, runs no test
and commits if the build succeeded: a failing test or lint leaves later runs
main's current state, and only a build that fails leaves them the older one.
It builds the format and clippy checks too, and keeps them even when one
fails, since the next run's quick checks start with them.
A failed run cannot carry a failure into the disk: Bazel keeps no failed
action's output and no failed test's result. `perf-log` mounts the disk and
commits nothing.

**Before the first commit** on main there is no disk, and every run builds
everything; the same holds after a `.bazelversion` change until it is on
main.

**Bound.** Outputs are replaced in place, so the disk grows only with old
downloads and toolchains. A run that finds more than 100 GB on it empties it
and builds from nothing. One run's state is 23 GB when most of it came from
the remote cache and 46 GB when the run built it all, so the bound stays
well over that: under it, every run empties the disk. The job summary
names the size each run found. Blacksmith evicts a disk unused for seven
days.

**The remote cache.** Blacksmith's runners also give Bazel a remote cache
of their own ("Enabling Blacksmith transparent cache" in a job's log;
nothing in this repository configures it). It serves a pull request what
main's disk does not hold, and it comes back empty after most of a day
without a run. The disk is what a run starts from then, and what keeps the
keyed outside checks' pass records ("Run outside Bazel").

## Disk

Bazel's files live outside the repository, in three places:

- **The shared compile cache**, `~/.cache/bazel-disk`: every action's
  outputs, for every worktree of this repository and of `../changelist`.
  Bazel trims it to 100 GB and to entries used in the last 7 days while a
  server sits idle; the 100 GB bound covers both repositories, whose
  `.bazelrc` files state the same bound. Change the two together.
- **Bazel's user root**, `~/Library/Caches/bazel/_bazel_$USER` on macOS:
  - one output base per worktree, of either repository (its
    `DO_NOT_BUILD_HERE` names the worktree), holding that worktree's
    outputs and its Bazel server. Files that came from the shared cache are
    APFS clones of its entries, so `du` counts them and the disk mostly
    does not;
  - `cache/repos/v1`, shared by every output base of every repository:
    `content_addressable` holds the downloads (toolchains, crates, npm
    packages, Chromium), `contents` the external repositories unpacked once
    for all output bases. Bazel removes an unpacked repository unused for
    a while on its own; nothing in this repository trims either;
  - `install`, Bazel's own binaries per version.
- **The checks' pass records**, `~/.cache/clax-checks`: empty files, one
  per passing keyed outside check ("Run outside Bazel").

`just bazel-gc` (`scripts/bazel-gc.sh`) applies the shared cache's bounds
now, removes the output bases of this repository's removed worktrees (a
server judged dead by `kill -0` on its PID file; changelist's output bases
are its own `bazel-gc`'s), and with `--report` prints real sizes. It warns
when `../changelist/.bazelrc` states another bound. Run it after removing
worktrees.

A worktree that only runs the recipes has no `target/` and no
`node_modules`: those come only from the native tools (a `-native` twin, a
plain `cargo` or `pnpm`, or a machine without Bazel), whose state is
per worktree and large (this branch's own worktree, used for native
comparisons, holds a 29 GB `target/`, 18 GB of it Cargo's incremental
state). `just clean` removes them.

## Speed

Measured 2026-10-16 on the owner's 12-core machine, shared with other
sessions' builds; each figure has the 1-minute load average beside it, and
any figure above a load of about 15 is noise more than signal.

| Case | Bazel | Native | Load |
|---|---|---|---|
| `just ci`, nothing changed | 12 s, 14 s, 20 s | 188 s, 192 s | 6–9, 38 / 10–49 |
| `just ci` in a fresh worktree at a commit another built | 34 s (155 s before the outside checks' passes were shared) | 644 s (cold `target/`, 6.7 GB) | 7–33 |
| `just test` after a clax-core comment edit | 96 s, 140 s | 86 s, 89 s | 21–35 |
| `just web-test` after a web shell edit | 43 s, 44 s | 26 s, 27 s | 10–17 |
| `just ci` after a clax-core edit | 433 s, 467 s | 306 s, 307 s | 7–14 |
| `just ci` after a web shell edit | 280 s, 293 s | 155 s, 262 s | 7–37 |
| `just watch`: restart after a web shell / clax-core edit | 12 s / 30 s | | 16–21 |

Bazel wins whenever the cache has the work: nothing changed, or a new
worktree. After an edit it is slower than Cargo. Where the time goes, after
a clax-core comment edit (Bazel's profile against `cargo test --no-run
--timings`, the same edit):

| Unit | Cargo (incremental) | Bazel |
|---|---|---|
| clax-core library | 6.8 s | 9.4 s (+ 6.2 s metadata) |
| clax-core unit tests | 8.0 s | 21.7 s |
| clax-mcp library | 3.2 s | 7.1 s (+ 5.2 s metadata) |
| clax-server library | 3.8 s | 31.6 s, and 31.7 s again for its test-feature variant |
| clax-server unit tests | 5.3 s | 33.4 s |
| clax-server integration tests | 6.0 s | 31.0 s |
| clax-cli binary / its unit tests | 3.9 s / 3.7 s | 12.1 s / 11.1 s |
| clax-cli, clax-mcp integration tests | 3.3 s, 3.6 s | 11.6 s, 14.1 s |
| whole build of the tests | 24 s | critical path 73 s of compiling, then 42 s running clax-server's integration tests |

The difference is rustc's incremental compilation, which Cargo's dev
profile uses and rules_rust does not: Bazel compiles every crate that
depends on the edited one whole. Turning it on (unsandboxed rustc with
`-Cincremental` in the output base) cut the compile path to about 25 s, but
it stays off: its directory grows with every build, and "Disk filling up
is a bigger issue right now than slightly slower incremental builds" (the
owner, 2026-10-16). Every source edit changes the crate's
metadata, so every dependent recompiles. What was done instead: the
integration tests run as a few targets per crate (`split_tests`), the
format check, clippy and the tests share one invocation, clax-cli's own
clippy pass runs after it (from 70 s on the critical path to 8 s), the web
UI's build no longer reads tests, and the slow checks outside Bazel are
skipped when their inputs passed before. Since 2026-10-20 `--ci` runs the
format check and clippy first, as quick checks that stop the run on a
failure ("CI"), and the tests' invocation finds their results done: a
broken lint now fails in minutes, at the cost of clippy no longer
overlapping the tests on a cold build.

The tables above predate the crate layout, which took the store out of clax-core, split clax-server into five crates, put
every embedded file in clax-embedded and test support in clax-testkit, so
no crate is compiled twice. `just test` after an edit, measured
2026-10-16/17 on the same machine (1-minute load before → after):

| Edit | Before the layout | After it, first run | After it, second run |
|---|---|---|---|
| clax-core comment (`ids.rs`) | 105 s (9→19) | 74 s (23→21) | 93 s (11→42) |
| route comment (`clax-server/src/routes/threads.rs`) | 138 s (19→24) | 56 s (19→20) | 79 s (42→35) |
| web shell comment (`web/shell/index.html`) | 96 s (15→17) | 50 s (20→21) | 74 s (35→34) |

The second run shared the machine with a load above 30, which the test
runs (half of every critical path) feel most. What a clax-core edit
compiles now: clax-core (3.3 s; its unit tests 6.3 s), clax-store (7.5 s;
its tests 15.3 s), clax-mcp, then clax-server's library once (15–18 s, no
test-feature variant) and the test binaries. A web edit rebuilds
`web/dist`, clax-embedded (0.5 s) and the binary (3–4 s) and reruns the
tests that serve it; it recompiles no daemon crate.

## For agents

- Run checks through the recipes (`just ci`, `just test`, …); report a
  native result as native.
- After any `Cargo.toml` or `Cargo.lock` change, run `just bazel-sync` and
  commit the result.
- After removing worktrees, run `just bazel-gc`.
- Never `bazelisk clean --expunge` to fix a cache problem in a worktree
  others share a server with; report it.

## Differences from Cargo

- **`CARGO_MANIFEST_DIR`** is the crate's path from the workspace root, and
  tests run from the runfiles root, which stands for the repository. Tests
  make a repository path absolute (`clax_fake_exe::repo()`) before handing
  it to a child.
- **`CARGO`** names nothing under Bazel; a test fallback that would run it
  fails loudly. Tests get `clax` through `CLAX_TEST_BIN`.
- **`CLAX_BUILD_COMMIT`** is `unknown` in every Bazel build. A deployed
  Worker names its commit by the `CLAX_BUILD_COMMIT` var deploy.mjs sets.
- **Embedded files in debug builds.** Bazel's debug `clax` embeds the web
  UI, the extension and the plugins (`--cfg clax_embedded`, rust-embed's
  `debug-embed`); Cargo's reads them from the checkout. The one test of
  that, `web::tests::an_embedded_build_carries_the_bridge` in
  clax-embedded, runs only
  under Bazel (`scripts/bazel-parity.py` knows it).
- **Features.** crate_universe keeps one feature list per crate, so Bazel's
  third-party crates have the workspace's merged features, as
  `cargo test --workspace` does, plus `debug-embed` on rust-embed.
- **The test binary.** Bazel's tests run `clax` built with its own
  features only, as the native gates' `CLAX_TEST_BIN` is.
- **The testkit in unit tests.** Bazel builds a crate's unit tests
  (`<lib>_lib_test`) without `clax-testkit`, which is for integration
  tests only (`unit_dev_deps` in `bazel/cargo.bzl`), but for a crate the
  testkit does not reach that asks for it (`lib_test_uses_testkit`:
  `crates/clax-worker`); Cargo gives every test
  target all dev-dependencies, so `cargo test -p clax-server --lib` builds
  the testkit and the server under it first, and a unit test that names
  `clax_testkit` compiles under Cargo and fails to under Bazel.
- **Debug information.** Workspace crates keep line tables, as Cargo's
  dev profile does; dependencies have none.
- **PATH.** Tests see `/usr/bin:/bin:/usr/sbin:/sbin` (`.bazelrc`), not the
  developer's PATH.
