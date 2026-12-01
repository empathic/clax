#!/usr/bin/env bash
# The box's half of scripts/planar-test.sh: runs in a fresh Planar box
# (Ubuntu with git, Node and sudo; no Rust), at the root of one commit's
# files, and runs the stages named (smoke, queues, rust). It installs what
# the stages need, builds once, runs every stage even after one fails, and
# exits non-zero if any failed. Each step prints the seconds since the
# start.
#
# Usage (in the box): bash scripts/planar-box-test.sh <stage>...
set -euo pipefail
cd "$(dirname "$0")/.."
[ $# -gt 0 ] || { echo "planar-box-test: name a stage: smoke queues rust" >&2; exit 2; }

t0="$(date +%s)"
step() { echo "== [$(($(date +%s) - t0))s] $*"; }
has() { case " $STAGES " in *" $1 "*) return 0 ;; *) return 1 ;; esac; }
STAGES="$*"
for s in "$@"; do
    case "$s" in smoke|queues|rust) ;; *) echo "planar-box-test: unknown stage $s" >&2; exit 2 ;; esac
done

step "box $(hostname): $(nproc) CPUs, $(awk '/MemTotal/ {printf "%d", $2 / 1048576}' /proc/meminfo) GB"

# The server's tests and a daemon under Playwright open more files than
# the box's default 1024, and some tests need a deeper stack.
ulimit -n 65536 2>/dev/null || ulimit -n "$(ulimit -Hn)"
export RUST_MIN_STACK=16777216 CARGO_TERM_COLOR=never CARGO_INCREMENTAL=0 CI=1

# The channel rust-toolchain.toml names, without the wasm and iOS targets
# it lists (no stage here builds for them).
channel="$(awk -F'"' '/^channel/ {print $2}' rust-toolchain.toml)"
[ -n "$channel" ] || { echo "planar-box-test: rust-toolchain.toml names no channel" >&2; exit 2; }
if [ ! -x "$HOME/.cargo/bin/cargo" ]; then
    step "installing Rust $channel"
    curl --proto '=https' --tlsv1.2 -fsSL https://sh.rustup.rs |
        sh -s -- -y -q --profile minimal --default-toolchain "$channel"
fi
# shellcheck source=/dev/null
. "$HOME/.cargo/env"
export RUSTUP_TOOLCHAIN="$channel"

# The daemon embeds web/dist when it is built, so the web build comes
# first for the stage that opens the web UI.
if has queues; then
    pnpm="$(awk -F'"' '/"packageManager"/ {print $4}' web/package.json)"
    if ! command -v pnpm >/dev/null; then
        step "installing $pnpm"
        sudo -n npm install -g --silent "$pnpm"
    fi
    step "web build"
    CLAX_BUILD=native ./scripts/run.sh web
fi

step "building clax"
cargo build -q -p clax-cli --bin clax
export CLAX_TEST_BIN="$PWD/target/debug/clax"

rc=0
run() {
    local name="$1"
    shift
    step "$name"
    if "$@"; then echo "PASS: $name"; else echo "FAIL: $name (exit $?)"; rc=1; fi
}

if has smoke; then
    cargo build -q -p clax-testkit --bin fake_host
    export CLAX_FAKE_HOST_BIN="$PWD/target/debug/fake_host"
    run "smoke: comment loop" bash scripts/smoke-comment-loop.sh
    run "smoke: ClaxBot surfaces" bash scripts/smoke-bot-surfaces.sh
fi
if has queues; then
    step "installing Chromium for Playwright"
    (cd web && pnpm exec playwright install --with-deps chromium >/dev/null)
    run "queues: Playwright project queues" \
        bash -c 'cd web && pnpm exec playwright test --project queues --reporter=list'
fi
if has rust; then
    run "rust: the daemon's crates" cargo test -q --no-fail-fast \
        -p clax-store -p clax-http -p clax-core -p clax-server -p clax-cli
fi
step "done: $([ "$rc" = 0 ] && echo every stage passed || echo a stage failed)"
exit "$rc"
