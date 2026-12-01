#!/usr/bin/env bash
# Runs Clax's checks on a one-shot Planar box, away from this machine: the
# box is made for the run, builds and tests one commit, and is deleted when
# the run ends (Planar's `run`). It gates nothing by itself: `just
# planar-test` runs it on demand, for a look at a commit or to gate one
# before it is pushed.
#
# Usage: scripts/planar-test.sh [--rev <commit>] [--size <size>]
#            [--timeout <time>] [--stage-timeout <time>] [--keep-on-failure]
#            [--dry-run] [stage...]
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
# --timeout is the whole run's limit (default 60m); --stage-timeout (default
# 40m) is how long one check may run, so that one hung test ends that check
# (named in the result, `FAIL: <check> (ended after the stage cap ...)`)
# and the later stages still run, instead of using the whole run's time.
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
# `exit-<N>` when the box's script did not finish, or `no-capacity` when
# the run was not started (below). The exit status is the box command's: 0
# when every stage passed, 124 when --timeout ended it, 125 when no box
# could be made or the run was not started. --keep-on-failure keeps a
# failed run's box (Planar prints its name; `ssh $PLANAR_SSH rm <box>` when
# done with it); --dry-run prints the ssh command and sends nothing.
#
# A box that dies under its run (`box-died`, exit 123) has so far not run
# out of anything of its own: on 2026-12-01 a 16 GiB box died 14 minutes
# into compiling with 12 GiB of memory and 70 GiB of disk free and nothing
# in its kernel's log, while its Planar's one host had more memory
# allotted to running boxes than a host of the default type has. Planar
# places a box on a host whose memory is already spoken for, so the likely
# cause is the host ending a box when its memory runs out. When a box
# dies the script says how much memory running boxes hold.
#
# The admission rule: set PLANAR_HOST_MEM_GIB to the memory, in GiB, of
# the host your boxes run on, and no run is started that the host cannot
# hold: when the memory of your boxes that are running or being made,
# plus this run's box, is more than the host's, nothing is started
# (`no-capacity`). The script counts the boxes Planar lists to you, so
# other people's boxes on the same host are not counted; leave them room
# in the number you set. Unset, the script says once that it does not
# check.
set -euo pipefail
cd "$(dirname "$0")/.."

die() { echo "planar-test: $*" >&2; exit 2; }

host="${PLANAR_SSH:-planar}"
rev=HEAD size=l timeout=60m stage_timeout=40m keep=0 dry=0
stages=()
while [ $# -gt 0 ]; do
    case "$1" in
        --rev) [ $# -ge 2 ] || die "--rev needs a commit"; rev="$2"; shift 2 ;;
        --size) [ $# -ge 2 ] || die "--size needs a size"; size="$2"; shift 2 ;;
        --timeout) [ $# -ge 2 ] || die "--timeout needs a time"; timeout="$2"; shift 2 ;;
        --stage-timeout) [ $# -ge 2 ] || die "--stage-timeout needs a time"; stage_timeout="$2"; shift 2 ;;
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
case "$size$timeout$stage_timeout" in *[!A-Za-z0-9]*) die "--size, --timeout and --stage-timeout take letters and digits only" ;; esac
[[ "$stage_timeout" =~ ^[0-9]+[smh]$ ]] || die "--stage-timeout is a number and s, m or h: $stage_timeout"

sha="$(git rev-parse --verify --quiet "$rev^{commit}")" || die "no commit named $rev"
short="$(git rev-parse --short "$sha")"

cmd=(ssh -o BatchMode=yes "$host" run --size "$size" --timeout "$timeout"
    -l task=clax-test -l "rev=$short")
[ "$keep" = 0 ] || cmd+=(--keep-on-failure)
cmd+=(-- "mkdir -p clax && tar -x -C clax && cd clax && PLANAR_STAGE_TIMEOUT=$stage_timeout bash scripts/planar-box-test.sh ${stages[*]}")

if [ "$dry" = 1 ]; then
    printf '%s\n' "${cmd[@]}"
    exit 0
fi

# allotted: the memory, in MiB, of your boxes that are running or being
# made, as Planar lists them; nothing when it cannot be read.
allotted() {
    ssh -o BatchMode=yes "$host" ls --json < /dev/null 2>/dev/null | python3 -c '
import json, sys
try:
    boxes = json.load(sys.stdin)
    print(sum(b.get("mem_mib", 0) for b in boxes if b.get("state") in ("running", "creating", "starting")))
except Exception:
    pass
' || true
}
# gib <MiB>: as GiB, to one decimal place.
gib() { awk -v m="$1" 'BEGIN { printf "%.1f", m / 1024 }'; }

# The admission rule: no run is started that the host cannot hold.
host_gib="${PLANAR_HOST_MEM_GIB:-}"
if [ -z "$host_gib" ]; then
    echo "planar-test: PLANAR_HOST_MEM_GIB is not set, so whether the host can hold this box is not checked" >&2
else
    case "$host_gib" in *[!0-9]*) die "PLANAR_HOST_MEM_GIB takes a whole number of GiB" ;; esac
    # Planar's named sizes (its `new --help`), in MiB.
    case "$size" in
        nano) box_mib=256 ;;
        xs) box_mib=512 ;;
        s) box_mib=2048 ;;
        m) box_mib=4096 ;;
        l) box_mib=8192 ;;
        xl) box_mib=16384 ;;
        2xl) box_mib=32768 ;;
        *) die "PLANAR_HOST_MEM_GIB is set and the memory of a size-$size box is not known here (nano xs s m l xl 2xl)" ;;
    esac
    held="$(allotted)"
    [ -n "$held" ] || die "PLANAR_HOST_MEM_GIB is set and $host's box list could not be read"
    if [ $((held + box_mib)) -gt $((host_gib * 1024)) ]; then
        echo "planar-test: not started: your running boxes hold $(gib "$held") GiB of memory and a size-$size box needs $(gib "$box_mib") more, over the host's $host_gib GiB (PLANAR_HOST_MEM_GIB)" >&2
        echo "planar-test: FAIL $sha no-capacity"
        exit 125
    fi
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
            123)
                failed=box-died
                held="$(allotted)"
                if [ -n "$held" ]; then held="$(gib "$held")"; else held="an unknown number of"; fi
                echo "planar-test: the box died under the run; your running boxes now hold $held GiB of memory on $host (see PLANAR_HOST_MEM_GIB in scripts/planar-test.sh)" >&2
                ;;
            *) failed="exit-$rc" ;;
        esac
    fi
    echo "planar-test: FAIL $sha $failed"
fi
exit "$rc"
