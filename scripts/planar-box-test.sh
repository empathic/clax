#!/usr/bin/env bash
# The box's half of scripts/planar-test.sh: runs in a fresh Planar box
# (Ubuntu with git, Node, Python and sudo; no Rust), at the root of one
# commit's files, and runs the stages named, in the order given (smoke,
# queues, rust, scripts, crates:<a>,<b>, bazel:<target>;
# scripts/planar-test.sh describes each). It installs only what those
# stages need, builds `clax` once, runs every stage even after one fails,
# and exits non-zero if any failed. Each step prints the seconds since the
# start.
#
# Its last line names what failed, for scripts/planar-test.sh to read:
# `planar-box-test: failed: <stage>...` (`setup` when it stopped before the
# stages ran), or `planar-box-test: passed`.
#
# Usage (in the box): bash scripts/planar-box-test.sh <stage>...
set -euo pipefail
cd "$(dirname "$0")/.."
[ $# -gt 0 ] || { echo "planar-box-test: name a stage: smoke queues rust scripts crates:<a>,<b> bazel:<target>" >&2; exit 2; }

need_rust=0 need_clax=0 need_web=0 need_lints=0 need_git=0 need_bazel=0 need_new_git=0
for s in "$@"; do
    case "$s" in
        smoke) need_rust=1 need_clax=1 ;;
        queues) need_rust=1 need_clax=1 need_web=1 ;;
        # The Rust tests run as scripts/quality_gates.sh runs them: after
        # the web build (a debug build serves web/dist from disk, and the
        # server's tests ask for the shell), with a git that capture runs
        # (clax-core's MIN_GIT; Ubuntu's is older).
        rust) need_rust=1 need_clax=1 need_web=1 need_new_git=1 ;;
        crates:?*) need_rust=1 need_clax=1 need_lints=1 need_web=1 need_new_git=1 ;;
        # The crate layers check reads `cargo metadata`; nothing is compiled.
        scripts) need_git=1 need_rust=1 ;;
        bazel:?*) need_bazel=1 ;;
        *) echo "planar-box-test: unknown stage $s" >&2; exit 2 ;;
    esac
done

# How long one check (one stage's one command) may run: PLANAR_STAGE_TIMEOUT,
# a number and s, m or h (scripts/planar-test.sh --stage-timeout).
STAGE_CAP="${PLANAR_STAGE_TIMEOUT:-40m}"
case "$STAGE_CAP" in
    [0-9]*[smh]) ;;
    *) echo "planar-box-test: PLANAR_STAGE_TIMEOUT is a number and s, m or h: $STAGE_CAP" >&2; exit 2 ;;
esac

t0="$(date +%s)"
step() { echo "== [$(($(date +%s) - t0))s] $*"; }
failed=()
ran=0
# However the script ends, its last line says what failed.
finish() {
    if [ "$ran" = 0 ]; then echo "planar-box-test: failed: setup"
    elif [ ${#failed[@]} -gt 0 ]; then echo "planar-box-test: failed: ${failed[*]}"
    else echo "planar-box-test: passed"; fi
}
trap finish EXIT

step "box $(hostname): $(nproc) CPUs, $(awk '/MemTotal/ {printf "%d", $2 / 1048576}' /proc/meminfo) GB"
mkdir -p "$HOME/.local/bin"
export PATH="$HOME/.local/bin:$PATH"

# The server's tests and a daemon under Playwright open more files than
# the box's default 1024, and some tests need a deeper stack.
ulimit -n 65536 2>/dev/null || ulimit -n "$(ulimit -Hn)"
export RUST_MIN_STACK=16777216 CARGO_TERM_COLOR=never CARGO_INCREMENTAL=0 CI=1

# git_at_least <version>: whether the box's git is that version or later.
git_at_least() {
    printf '%s\n' "$1" "$(git version | awk '{print $3}')" | sort -V -C
}
if [ "$need_new_git" = 1 ]; then
    # `pub const MIN_GIT: (u32, u32) = (2, 44);`
    min_git="$(awk -F'[(,]' '/const MIN_GIT:/ {gsub(/[^0-9]/, "", $4); gsub(/[^0-9]/, "", $5); print $4 "." $5}' crates/clax-core/src/gitctx.rs)"
    case "$min_git" in [0-9]*.[0-9]*) ;; *) min_git=2.44 ;; esac
    if ! git_at_least "$min_git"; then
        step "installing a git of $min_git or later (the box has $(git version | awk '{print $3}'))"
        # A fresh box has no package lists yet.
        if ! command -v add-apt-repository >/dev/null; then
            sudo -n apt-get update -qq >/dev/null
            sudo -n DEBIAN_FRONTEND=noninteractive apt-get install -y -qq software-properties-common >/dev/null
        fi
        sudo -n add-apt-repository -y ppa:git-core/ppa >/dev/null
        sudo -n apt-get update -qq >/dev/null
        sudo -n apt-get install -y -qq git >/dev/null
        git_at_least "$min_git" || { echo "planar-box-test: git is still $(git version | awk '{print $3}'), older than $min_git" >&2; exit 2; }
        git version
    fi
fi

if [ "$need_git" = 1 ] && [ ! -e .git ]; then
    # The script gates list the repository's files with git. A repository
    # of the box's own, holding exactly the files that were sent: it has no
    # remote and no credential.
    step "a local git repository of the files sent"
    git init -q
    git -c user.name=planar-test -c user.email=planar-test@localhost add -A
    git -c user.name=planar-test -c user.email=planar-test@localhost commit -q -m "the files sent"
fi

if [ "$need_rust" = 1 ]; then
    # The channel rust-toolchain.toml names, without the wasm and iOS
    # targets it lists (no stage here builds for them).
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
    if [ "$need_lints" = 1 ]; then
        step "installing rustfmt and clippy"
        rustup component add rustfmt clippy
    fi
fi

# The daemon embeds web/dist when it is built, so the web build comes
# first for the stage that opens the web UI.
if [ "$need_web" = 1 ]; then
    pnpm="$(awk -F'"' '/"packageManager"/ {print $4}' web/package.json)"
    if ! command -v pnpm >/dev/null; then
        step "installing $pnpm"
        sudo -n npm install -g --silent "$pnpm"
    fi
    step "web build"
    CLAX_BUILD=native ./scripts/run.sh web
fi

if [ "$need_clax" = 1 ]; then
    step "building clax"
    cargo build -q -p clax-cli --bin clax
    export CLAX_TEST_BIN="$PWD/target/debug/clax"
fi

if [ "$need_git" = 1 ] && ! command -v just >/dev/null; then
    # just's own release: Ubuntu's package is older than the justfile's
    # attributes.
    step "installing just"
    curl --proto '=https' --tlsv1.2 -fsSL https://just.systems/install.sh |
        bash -s -- --to "$HOME/.local/bin" >/dev/null 2>&1
    just --version
fi

if [ "$need_bazel" = 1 ] && ! command -v bazelisk >/dev/null; then
    step "installing Bazelisk"
    case "$(uname -m)" in
        x86_64) arch=amd64 ;;
        aarch64|arm64) arch=arm64 ;;
        *) echo "planar-box-test: no Bazelisk for $(uname -m)" >&2; exit 2 ;;
    esac
    curl --proto '=https' --tlsv1.2 -fsSL -o "$HOME/.local/bin/bazelisk" \
        "https://github.com/bazelbuild/bazelisk/releases/latest/download/bazelisk-linux-$arch"
    chmod +x "$HOME/.local/bin/bazelisk"
fi

ran=1
# check <what fails> <name> <command...>: runs one check; a failure adds
# <what fails> to the last line, once.
check() {
    local token="$1" name="$2" rc=0
    shift 2
    step "$name"
    # A check that hangs is ended after STAGE_CAP (its whole process group,
    # then killed 30 seconds later if it ignores that), so one hung test
    # costs that long and not the run's whole time limit.
    timeout --kill-after=30 "$STAGE_CAP" "$@" || rc=$?
    if [ "$rc" = 0 ]; then
        echo "PASS: $name"
    else
        if [ "$rc" = 124 ] || [ "$rc" = 137 ]; then
            echo "FAIL: $name (ended after the stage cap of $STAGE_CAP, PLANAR_STAGE_TIMEOUT; it was hung or slow)"
        else
            echo "FAIL: $name (exit $rc)"
        fi
        case " ${failed[*]:-} " in *" $token "*) ;; *) failed+=("$token") ;; esac
    fi
}

# gates <lane> <stage>: the `run "<name>" <command>` lines of a lane of
# scripts/quality_gates.sh, each as a check, so the list is that file's
# and is not kept twice. cargo's own lines are other stages' work.
gates() {
    local lane="$1" token="$2" line name cmd n=0
    while IFS= read -r line; do
        [[ "$line" =~ ^[[:space:]]*run[[:space:]]+\"([^\"]+)\"[[:space:]]+(.*)$ ]] || continue
        name="${BASH_REMATCH[1]}" cmd="${BASH_REMATCH[2]}"
        cmd="${cmd%&&}"
        case "$cmd" in cargo\ *) continue ;; esac
        n=$((n + 1))
        check "$token" "$token: $name" bash -c "$cmd"
    done < <(awk -v lane="$lane" '$0 ~ "^" lane "\\(\\) \\{" { on = 1; next } on && /^\}/ { on = 0 } on' scripts/quality_gates.sh)
    if [ "$n" = 0 ]; then
        check "$token" "$token: scripts/quality_gates.sh has a $lane with checks to run" false
    fi
}

for s in "$@"; do
    case "$s" in
        smoke)
            step "building fake_host"
            if cargo build -q -p clax-testkit --bin fake_host; then
                export CLAX_FAKE_HOST_BIN="$PWD/target/debug/fake_host"
                check smoke "smoke: comment loop" bash scripts/smoke-comment-loop.sh
                check smoke "smoke: ClaxBot surfaces" bash scripts/smoke-bot-surfaces.sh
            else
                check smoke "smoke: fake_host builds" false
            fi
            ;;
        queues)
            check queues "queues: Chromium for Playwright" \
                bash -c 'cd web && pnpm exec playwright install --with-deps chromium >/dev/null'
            check queues "queues: Playwright project queues" \
                bash -c 'cd web && pnpm exec playwright test --project queues --reporter=list'
            ;;
        rust)
            check rust "rust: the daemon's crates" cargo test -q --no-fail-fast \
                -p clax-store -p clax-http -p clax-core -p clax-server -p clax-cli
            ;;
        scripts)
            gates lane_scripts scripts
            gates lane_lint scripts
            ;;
        crates:*)
            check crates:fmt "crates: cargo fmt --check" cargo fmt --all -- --check
            IFS=, read -r -a crates <<< "${s#crates:}"
            for c in "${crates[@]}"; do
                # As scripts/quality_gates.sh has it: clax-commands' own
                # disallowed methods are errors, the other crates' timing
                # lint is for test code only.
                if [ "$c" = clax-commands ]; then
                    check "crates:$c" "crates: clippy $c" cargo clippy -q -p "$c" --all-targets -- -D warnings
                else
                    check "crates:$c" "crates: clippy $c" cargo clippy -q -p "$c" --all-targets -- \
                        -D warnings -A clippy::disallowed_methods
                fi
                check "crates:$c" "crates: test $c" cargo test -q -p "$c" --no-fail-fast
            done
            ;;
        bazel:*)
            check "$s" "bazel test ${s#bazel:}" \
                bazelisk test --lockfile_mode=error "--jobs=$(nproc)" "${s#bazel:}"
            ;;
    esac
done
step "done: $([ ${#failed[@]} = 0 ] && echo every stage passed || echo "failed: ${failed[*]}")"
[ ${#failed[@]} = 0 ]
