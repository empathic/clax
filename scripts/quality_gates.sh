#!/usr/bin/env bash
# Runs every check CI runs. Pass --verbose to stream each gate's output, each
# line prefixed with its gate's name.
#
# The web UI is built and its unit tests run first, alone. The other
# independent gates then run concurrently in lanes (browser e2e, Rust,
# web, the release build, Pi, opencode, scripts, the Worker, wasm32, the Flutter
# app), each printing a line per gate as it finishes; the lanes that take
# longest start first. At the end a table gives each gate's time and the
# total; times are reported, never judged. Performance is measured on
# demand and gates nothing: `just perf` runs the benchmarks.
#
# The script is functions and one call at its end, so bash reads all of it
# before running any of it: editing this file during a run cannot break that
# run.
main() {
set -euo pipefail
cd "$(dirname "$0")/.."
# One run at a time per checkout: parallel runs corrupt each other (an
# `pnpm install` replaces node_modules under the other's tests). The lock lives in
# this checkout's git dir, so separate worktrees still run in parallel; it
# goes with its run, however that run ends (scripts/lib/checkout-lock.sh).
# shellcheck source=scripts/lib/checkout-lock.sh
. scripts/lib/checkout-lock.sh
checkout_lock "$(git rev-parse --git-dir)/quality-gates.flock" "the quality gates running in this checkout"
GATES_TMP="$(mktemp -d "${TMPDIR:-/tmp}/clax-gates.XXXXXX")"
GATES_TMP="$(cd "$GATES_TMP" && pwd -P)"
LANES=""
START="$(now)"
trap 'finish' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
VERBOSE="${1:-}"
PLAYWRIGHT_INSTALL="pnpm exec playwright install chromium"
if [ -n "${CI:-}" ]; then PLAYWRIGHT_INSTALL="pnpm exec playwright install --with-deps chromium"; fi
export PLAYWRIGHT_INSTALL
# One debug `clax` for every gate that runs the binary:
# the Rust tests that cannot name it (CLAX_TEST_BIN), the plugin wrapper
# test, the comment loop, the Pi tests and the browser tests' daemons. A
# copy, so a later `cargo build` that replaces target/debug/clax cannot pull
# it from under a running gate, kept under target/clax-bin by its content
# (scripts/stable-bin.sh) and named here by a symbolic link. macOS assesses
# a new executable on its first run, which can take minutes on a loaded
# machine: a kept copy pays that once per build, not once per run, and pays
# it when it is made, never inside a gate's time limit (scripts/fake-exe.sh
# does the same for the gates' fakes).
export CLAX_TEST_BIN="$GATES_TMP/debug/clax"
# The daemons the tests start keep their homes unseeded (the Clax Quickstart
# is off: [gallery] quickstart).
export CLAX_GALLERY__QUICKSTART=false

# --- lanes ------------------------------------------------------------------

lane_web() {
    run "web sdk build"         bash -c 'cd web && pnpm run build:sdk' &&
    run "web bundle size"       bash -c 'cd web && node scripts/bundle-size.mjs' &&
    run "web sdk package"       bash -c 'cd web && pnpm run test:sdk --reporter=dot' &&
    run "web lint"              bash -c 'cd web && pnpm run lint' &&
    run "web typecheck"         bash -c 'cd web && pnpm run typecheck'
}
lane_pi() {
    run "pi pnpm install"         scripts/pnpm-install-stamped.sh plugins/pi --silent &&
    await clax-built rust &&
    run "pi extension"          bash -c 'cd plugins/pi && pnpm run typecheck && pnpm run test --reporter=dot'
}
lane_opencode() {
    run "opencode pnpm install"   scripts/pnpm-install-stamped.sh plugins/opencode --silent &&
    run "opencode plugin"       bash -c 'cd plugins/opencode && pnpm run typecheck && pnpm run test'
}
lane_scripts() {
    run "justfile"              scripts/test-justfile.sh &&
    run "release scripts"       scripts/test-release.sh &&
    run "release command"       scripts/test-release-script.sh &&
    run "SDK release command"   scripts/test-release-sdk.sh &&
    run "version bump"          scripts/test-check-version-bump.sh &&
    run "prod GitHub setup"     scripts/test-setup-prod-github.sh &&
    run "tool hook gate"        scripts/test-tool-hook.sh &&
    run "extension signing"     scripts/test-extension-signing.sh &&
    run "stable bin"            scripts/test-stable-bin.sh &&
    run "checkout lock"         scripts/test-checkout-lock.sh &&
    run "fake exe"              scripts/test-fake-exe.sh &&
    run "build app clax"        bash scripts/test-build-app-clax.sh
}
lane_installer() {
    run "release installer"     scripts/test-install.sh
}
lane_dev() {
    run "dev scripts"           scripts/test-dev.sh
}
lane_plugins() {
    run "plugins"               scripts/test-plugins.sh
}
lane_binary() {
    await clax-built rust &&
    run "plugin wrapper"        scripts/test-ensure-clax.sh &&
    run "comment loop"          scripts/smoke-comment-loop.sh
}
# Web e2e starts once cargo has built and checked everything (at once on a
# warm cache), so no compile loads the machine under the browser tests.
# Worker e2e follows web e2e, one browser suite at a time.
lane_e2e() {
    run "playwright browser"    bash -c 'cd web && $PLAYWRIGHT_INSTALL >/dev/null' &&
    await tests-built rust &&
    await linted lint &&
    await release-built release &&
    run "web e2e"               bash -c 'cd web && pnpm run e2e' &&
    await worker-built worker &&
    run "worker e2e"            bash -c 'cd crates/clax-worker && node e2e.mjs --no-build' &&
    run "worker hosted e2e"     bash -c 'cd crates/clax-worker && node e2e-hosted.mjs --no-build'
}
# The Rust tests are built before clippy runs, so they start running as soon
# as they can: cargo builds one thing at a time in target/, and clippy's
# checks share no artifacts with the test build. The test build's `clax`
# (the one the Rust tests name) is run once when it is built, as
# stable-bin.sh runs each new copy it keeps.
lane_rust() {
    run "build clax"            bash -c 'cargo build -q -p clax-cli && mkdir -p "$(dirname "$CLAX_TEST_BIN")" && kept="$(scripts/stable-bin.sh target/debug/clax target/clax-bin/debug)" && ln -sfn "$PWD/$kept" "$CLAX_TEST_BIN"' &&
    mark clax-built &&
    if cargo nextest --version >/dev/null 2>&1; then
        run "build tests"       bash -c 'cargo nextest run --cargo-quiet --workspace --no-run && target/debug/clax --version >/dev/null' &&
        mark tests-built &&
        run "cargo nextest"     cargo nextest run --workspace --no-fail-fast
    else
        run "build tests"       bash -c 'cargo test -q --workspace --no-run && target/debug/clax --version >/dev/null' &&
        mark tests-built &&
        run "cargo test"        bash -c 'echo "WARNING: cargo-nextest is not installed, so the Rust tests ran under cargo test (slower); install it with: cargo install --locked cargo-nextest"; cargo test --workspace'
    fi
}
lane_lint() {
    # No `unsafe` in any Rust source (the `unsafe_code` lint forbids it too).
    run "no unsafe code"        scripts/check-no-unsafe.sh &&
    # Each crate depends only on the crates above it in the layout.
    run "crate layers"          scripts/test-check-crate-layers.sh &&
    # Product code changes a clax's access through change_access, never a
    # store writer kept for tests.
    run "access writers"        bash -c "scripts/test-check-access-writers.sh >/dev/null && scripts/check-access-writers.sh" &&
    # No hard links in any source or script; a symbolic link does instead.
    run "no hard links"         bash -c "scripts/test-check-no-hard-links.sh >/dev/null && scripts/check-no-hard-links.sh" &&
    # No pipefail pipeline ends in a reader that stops early (grep -q,
    # head): its writer can die of SIGPIPE and fail a pipeline that matched.
    run "pipefail pipes"        bash -c "scripts/test-check-pipefail-pipes.sh >/dev/null && scripts/check-pipefail-pipes.sh" &&
    run "cargo fmt --check"     cargo fmt --all -- --check &&
    await tests-built rust &&
    # clippy.toml's timing rules are for test code only (.bazelrc's
    # build:clippy): the lint is allowed and test code turns it back on;
    # clax-commands' own disallowed methods are errors in a run of their own.
    run "cargo clippy"          cargo clippy --workspace --all-targets -- -D warnings -A clippy::disallowed_methods &&
    run "cargo clippy (clax-commands)" cargo clippy -p clax-commands --all-targets -- -D warnings &&
    mark linted
}
# crates/clax-worker, whose format check, tests and clippy (the SQLite
# VFS's among them) the workspace's lanes above run: the config deploy.mjs
# generates (test-deploy-config.mjs), then the wasm build under `wrangler
# dev --local` across a restart (test-wasm.mjs).
# The e2e lane then runs the Clax instance in two browsers on that build
# (e2e.mjs), then as a hosted Clax with its site hosts (e2e-hosted.mjs),
# after the other browser suites.
lane_worker() {
    run "worker pnpm install"   scripts/pnpm-install-stamped.sh crates/clax-worker --silent &&
    run "worker deploy config"  bash -c 'cd crates/clax-worker && node test-deploy-config.mjs' &&
    run "worker wasm"           bash -c 'cd crates/clax-worker && node test-wasm.mjs' &&
    mark worker-built
}
# The crates a hosted Worker runs, checked for wasm32-unknown-unknown with
# warnings denied. It needs the rustup target and an LLVM with a wasm32
# backend, and fails saying which is missing (scripts/check-wasm.sh).
lane_wasm() {
    run "wasm32 check"          scripts/check-wasm.sh
}
# The Flutter app's analysis and tests (apps/clax_app/tool/check.sh).
# Skipped where Flutter is not installed.
lane_app() {
    if ! command -v flutter >/dev/null 2>&1; then
        echo "app: skipped (flutter not found)"; return 0
    fi
    run "app (flutter analyze + test)" bash -c 'cd apps/clax_app && tool/check.sh'
}
lane_release() {
    run "release build"         cargo build -q --release -p clax-cli &&
    mark release-built
}

# The web UI is built first: a debug build serves web/dist from disk and a
# release build embeds it. The shell's unit tests include timing-sensitive
# ones, so they run next, with nothing else loading the machine.
echo "quality gates: web build and unit tests"
run "web pnpm install"       scripts/pnpm-install-stamped.sh web --silent || exit 1
run "web build"             scripts/build-web.sh || exit 1
run "web unit"              bash -c 'cd web && pnpm run test --reporter=dot' || exit 1

# Web e2e runs beside the other lanes: they wait mostly on processes and
# sockets, not the CPU, while the browser tests need the CPU.
echo "quality gates: concurrent lanes (browser e2e, Rust, web, Pi, opencode, scripts, the Worker, wasm32, release build, app)"
lane e2e lane_e2e
lane rust lane_rust
lane installer lane_installer
lane binary lane_binary
lane dev lane_dev
lane scripts lane_scripts
lane pi lane_pi
lane opencode lane_opencode
lane web lane_web
lane plugins lane_plugins
lane worker lane_worker
lane lint lane_lint
lane wasm lane_wasm
lane release lane_release
lane app lane_app
FAILED=""
for entry in $LANES; do
    if ! wait "${entry%%:*}"; then FAILED="$FAILED ${entry#*:}"; fi
done
LANES=""
if [ -n "$FAILED" ]; then
    echo
    echo "quality gates: FAIL in lane(s):$FAILED"
    exit 1
fi

echo "all gates passed"
}

# --- helpers (defined before main runs; see the note at the top) -------------

# Seconds since the epoch, to the millisecond.
now() { python3 -c 'import time; print("%.3f" % time.time())'; }

# run NAME CMD...: runs one gate, records its time and prints its verdict.
# Its output goes to a log, printed in full when it fails.
run() {
    local name="$1"; shift
    local log t0 rc
    log="$GATES_TMP/log.$(printf '%s' "$name" | tr -c 'A-Za-z0-9' '_')"
    t0="$(now)"
    if [ "$VERBOSE" = "--verbose" ]; then
        set +e
        "$@" 2>&1 | awk -v p="[$name] " '{ print p $0; fflush() }'
        rc="${PIPESTATUS[0]}"
        set -e
    else
        set +e
        "$@" >"$log" 2>&1
        rc=$?
        set -e
    fi
    local dt
    dt="$(awk -v t0="$t0" -v t1="$(now)" 'BEGIN { printf "%.1f", t1 - t0 }')"
    printf '%s\t%s\t%s\n' "$name" "$dt" "$rc" >> "$GATES_TMP/times"
    if [ "$rc" = 0 ]; then
        # A gate that passed without judging (no budgets on this platform,
        # say) still says so, and a NOTE: line (measurements kept for
        # re-tuning budgets) shows in a passing run's output too.
        { printf '%-30s ok    %6ss\n' "$name" "$dt"
          [ "$VERBOSE" = "--verbose" ] || grep -E '^(WARNING|NOTE): ' "$log" || true; } | flush
        return 0
    fi
    { printf '%-30s FAIL  %6ss\n' "$name" "$dt"
      [ "$VERBOSE" = "--verbose" ] || sed "s/^/  [$name] /" "$log"; } | flush
    return 1
}

# Writes stdin to stdout in one write where it fits, so concurrent lanes'
# verdicts do not interleave mid-line.
flush() { python3 -c 'import os, sys; os.write(1, sys.stdin.buffer.read())'; }

# lane NAME FUNCTION: runs FUNCTION in the background; NAME.done marks its end.
lane() {
    # shellcheck disable=SC2064 # the lane's name is fixed when it starts
    ( trap "touch '$GATES_TMP/$1.done'" EXIT; "$2" ) &
    LANES="$LANES $!:$1"
}

# mark NAME: tells lanes awaiting NAME to go on.
mark() { touch "$GATES_TMP/$1.ready"; }

# await NAME LANE: waits until NAME is marked; fails when LANE ended without
# marking it (one of its gates failed). No time limit: LANE always ends,
# and its EXIT trap marks that end.
await() {
    while [ ! -e "$GATES_TMP/$1.ready" ]; do
        if [ -e "$GATES_TMP/$2.done" ] && [ ! -e "$GATES_TMP/$1.ready" ]; then
            printf '%-30s skipped: the %s lane failed\n' "(waiting for $1)" "$2" | flush
            return 1
        fi
        sleep 0.2
    done
}

# Every descendant of a PID, children before their parent's siblings.
descendants() {
    local kid
    for kid in $(ps -A -o pid= -o ppid= | awk -v p="$1" '$2 == p { print $1 }'); do
        echo "$kid"
        descendants "$kid"
    done
}

# The timing table, the lanes stopped and the scratch directory removed.
finish() {
    local rc=$? entry pids
    for entry in $LANES; do
        pids="${entry%%:*} $(descendants "${entry%%:*}")"
        kill $pids 2>/dev/null || true
    done
    if [ -s "$GATES_TMP/times" ]; then
        echo
        echo "gate times (reported only; a slow gate never fails the run):"
        awk -F'\t' '{ printf "  %-30s %7ss%s\n", $1, $2, ($3 == 0 ? "" : "  (failed)") }' "$GATES_TMP/times"
        awk -v t0="$START" -v t1="$(now)" 'BEGIN { printf "  %-30s %7.1fs\n", "total (wall clock)", t1 - t0 }'
    fi
    rm -rf "$GATES_TMP"
    exit "$rc"
}

main "$@"; exit
