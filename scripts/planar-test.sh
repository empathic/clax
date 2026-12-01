#!/usr/bin/env bash
# Runs Clax's checks on a one-shot Planar box, away from this machine: the
# box is made for the run, builds and tests one commit, and is deleted when
# the run ends (Planar's `run`). It gates nothing by itself: `just
# planar-test` runs it on demand, for a look at a commit or to gate one
# before it is pushed.
#
# Usage: scripts/planar-test.sh [--rev <commit>] [--size <size>]
#            [--timeout <time>] [--keep-on-failure] [--dry-run] [stage...]
#
# Stages (scripts/planar-box-test.sh runs them in the box, in the order
# given; default: smoke queues):
#   smoke             scripts/smoke-comment-loop.sh and
#                     scripts/smoke-bot-surfaces.sh (no model: a scripted
#                     MCP client, a scripted model, fake hosts)
#   queues            the Playwright project `queues` (web/e2e: queues,
#                     feedback, feedback-loop), on a daemon built from the
#                     same commit
#   rust              the Rust tests of the daemon's crates
#   crates:<a>,<b>    for exactly the crates named: `cargo fmt --check`,
#                     clippy as scripts/quality_gates.sh runs it, and
#                     `cargo test -p <crate> --no-fail-fast`
#   scripts           the gates of scripts/quality_gates.sh that compile no
#                     Rust: its scripts lane and its lint lane's checks
#                     that are not cargo's, read from that file
#   bazel:<target>    `bazel test <target>` with Bazelisk, as CI runs it
#                     (--lockfile_mode=error), e.g. bazel://scripts:planar_test
# crates: and bazel: may be given more than once. A box that runs only
# scripts and bazel: stages compiles nothing with Cargo (scripts installs
# the toolchain, for `cargo metadata`; bazel: alone installs no Rust).
#
# What is isolated: the box has a disk, ports and Clax homes of its own, so
# no build or daemon of the run touches this machine, ~/.clax or a dev home.
# It gets the commit's files only (`git archive`, sent over ssh's stdin): no
# .git, no credential, no push access, and nothing is fetched from the
# repository's remote, so a commit can be tested before it is pushed.
# Uncommitted work is not sent; commit it first, or name another commit
# with --rev (default HEAD). The box's own script,
# scripts/planar-box-test.sh, is sent from the working tree, so a commit
# from before it existed can be tested too.
#
# PLANAR_SSH names the ssh host that answers Planar's commands (default
# `planar`, an alias in ~/.ssh/config for your Planar's address).
#
# The last line of stdout is the result, for a script to read:
#   planar-test: PASS <commit>
#   planar-test: FAIL <commit> <what failed>...
# where each thing that failed is a stage as it was named (`smoke`,
# `crates:clax-store` for one crate of a crates: stage, `crates:fmt`,
# `bazel://scripts:planar_test`), `setup` when the box could not install or
# build what the stages need, or `timeout`, `no-box`, `box-died` or
# `exit-<N>` when the box's script did not finish. The exit status is the
# box command's: 0 when every stage passed, 124 when --timeout ended it,
# 125 when no box could be made. --keep-on-failure keeps a failed run's box
# (Planar prints its name; `ssh $PLANAR_SSH rm <box>` when done with it);
# --dry-run prints the ssh command and sends nothing.
set -euo pipefail
cd "$(dirname "$0")/.."

die() { echo "planar-test: $*" >&2; exit 2; }

host="${PLANAR_SSH:-planar}"
rev=HEAD size=l timeout=60m keep=0 dry=0
stages=()
while [ $# -gt 0 ]; do
    case "$1" in
        --rev) [ $# -ge 2 ] || die "--rev needs a commit"; rev="$2"; shift 2 ;;
        --size) [ $# -ge 2 ] || die "--size needs a size"; size="$2"; shift 2 ;;
        --timeout) [ $# -ge 2 ] || die "--timeout needs a time"; timeout="$2"; shift 2 ;;
        --keep-on-failure) keep=1; shift ;;
        --dry-run) dry=1; shift ;;
        smoke|queues|rust|scripts) stages+=("$1"); shift ;;
        # These reach a remote shell as words of one command line, so each
        # is held to the characters a crate's or a target's name is made of.
        crates:*)
            [[ "$1" =~ ^crates:[a-z0-9_-]+(,[a-z0-9_-]+)*$ ]] || die "crates: takes crate names with commas between: $1"
            stages+=("$1"); shift ;;
        bazel:*)
            [[ "$1" =~ ^bazel:[A-Za-z0-9_/.:@+-]+$ ]] || die "bazel: takes one target: $1"
            stages+=("$1"); shift ;;
        *) die "unknown argument: $1 (stages: smoke queues rust scripts crates:<a>,<b> bazel:<target>)" ;;
    esac
done
[ ${#stages[@]} -gt 0 ] || stages=(smoke queues)
case "$size$timeout" in *[!A-Za-z0-9]*) die "--size and --timeout take letters and digits only" ;; esac

sha="$(git rev-parse --verify --quiet "$rev^{commit}")" || die "no commit named $rev"
short="$(git rev-parse --short "$sha")"

cmd=(ssh -o BatchMode=yes "$host" run --size "$size" --timeout "$timeout"
    -l task=clax-test -l "rev=$short")
[ "$keep" = 0 ] || cmd+=(--keep-on-failure)
cmd+=(-- "mkdir -p clax && tar -x -C clax && cd clax && bash scripts/planar-box-test.sh ${stages[*]}")

if [ "$dry" = 1 ]; then
    printf '%s\n' "${cmd[@]}"
    exit 0
fi

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
git archive --format=tar -o "$tmp/src.tar" "$sha"
# The working tree's box script, after the commit's own (the later entry
# is the one tar leaves in place).
tar -rf "$tmp/src.tar" scripts/planar-box-test.sh
echo "planar-test: $short (${stages[*]}) on a size-$size box of $host" >&2

# The box's output is shown as it comes and kept, for the line in which
# its script names what failed.
rc=0
"${cmd[@]}" < "$tmp/src.tar" | tee "$tmp/out" || rc="${PIPESTATUS[0]}"
failed="$(awk '/^planar-box-test: failed:/ { sub(/^planar-box-test: failed: */, ""); last = $0; seen = 1 } END { if (seen) print last }' "$tmp/out")"
if [ "$rc" = 0 ]; then
    echo "planar-test: PASS $sha"
else
    if [ -z "$failed" ]; then
        case "$rc" in
            124) failed=timeout ;;
            125) failed=no-box ;;
            123) failed=box-died ;;
            *) failed="exit-$rc" ;;
        esac
    fi
    echo "planar-test: FAIL $sha $failed"
fi
exit "$rc"
