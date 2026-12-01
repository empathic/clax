#!/usr/bin/env bash
# Runs Clax's checks on a one-shot Planar box, away from this machine: the
# box is made for the run, builds and tests one commit, and is deleted when
# the run ends (Planar's `run`). It gates nothing: `just planar-test` runs
# it on demand.
#
# Usage: scripts/planar-test.sh [--rev <commit>] [--size <size>]
#            [--timeout <time>] [--keep-on-failure] [--dry-run] [stage...]
#
# Stages (scripts/planar-box-test.sh runs them in the box; default: smoke
# queues):
#   smoke    scripts/smoke-comment-loop.sh and scripts/smoke-bot-surfaces.sh
#            (no model: a scripted MCP client, a scripted model, fake hosts)
#   queues   the Playwright project `queues` (web/e2e: queues, feedback,
#            feedback-loop), on a daemon built from the same commit
#   rust     the Rust tests of the daemon's crates
#
# What is isolated: the box has a disk, ports and Clax homes of its own, so
# no build or daemon of the run touches this machine, ~/.clax or a dev home.
# It gets the commit's files only (`git archive`, sent over ssh's stdin): no
# .git, no credential, no push access. Uncommitted work is not sent; commit
# it first, or name another commit with --rev (default HEAD). The box's own
# script, scripts/planar-box-test.sh, is sent from the working tree, so a
# commit from before it existed can be tested too.
#
# PLANAR_SSH names the ssh host that answers Planar's commands (default
# `planar`, an alias in ~/.ssh/config for your Planar's address). The exit
# status is the box command's: 0 when every stage passed, 124 when
# --timeout ended it, 125 when no box could be made. --keep-on-failure
# keeps a failed run's box (Planar prints its name; `ssh $PLANAR_SSH rm
# <box>` when done with it); --dry-run prints the ssh command and sends
# nothing.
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
        smoke|queues|rust) stages+=("$1"); shift ;;
        *) die "unknown argument: $1 (stages: smoke queues rust)" ;;
    esac
done
[ ${#stages[@]} -gt 0 ] || stages=(smoke queues)
# These reach a remote shell as words of one command line.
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
"${cmd[@]}" < "$tmp/src.tar"
