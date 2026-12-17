#!/usr/bin/env bash
# Builds the Worker of an older commit for the upgrade rehearsal
# (e2e-upgrade.mjs): what that commit deploys, to run under `wrangler dev
# --local` before this checkout's Worker takes over its state.
#
#   crates/clax-worker/upgrade-base.sh [<commit>] [-- <bazel flags>...]
#
# <commit> defaults to the merge base of HEAD and main. The commit's tree
# (`git archive`, no git worktree) is built with Bazel in a workspace of its
# own, build/upgrade-base/<sha>/src at the repository root (git-ignored and
# outside Bazel's view of this workspace, .bazelignore), with this
# checkout's uncommitted Bazel setup (user.bazelrc, tools/bazel,
# tools/barnburner) copied beside it so it shares the same cache. The
# outputs are copied (never linked) to build/upgrade-base/<sha>/:
#
#   worker/          //crates/clax-worker:bundle (index.js, index_bg.wasm, ...)
#   web-dist/        //web:dist, the web UI that Worker serves
#   wrangler.jsonc   the commit's own, whose bindings and migrations its
#                    Worker needs
#   commit           the commit's full SHA
#
# A directory that has `commit` already is kept as it is: delete it to
# build again. The last line printed is the directory, which
# e2e-upgrade.mjs takes as CLAX_UPGRADE_OLD. The workspace's Bazel server is
# shut down at the end; `bazelisk clean --expunge` in its src/ (or `just
# bazel-gc`) gives back its output base.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
cd "$root"

ref=""
if [ $# -gt 0 ] && [ "$1" != -- ]; then
    ref="$1"
    shift
fi
[ "${1:-}" != -- ] || shift
if [ -z "$ref" ]; then
    ref="$(git merge-base HEAD main)"
fi
sha="$(git rev-parse --verify "$ref^{commit}")"
dest="$root/build/upgrade-base/$sha"
if [ -f "$dest/commit" ]; then
    echo "upgrade-base: $sha is built already" >&2
    echo "$dest"
    exit 0
fi

bazel="$(command -v bazelisk || command -v bazel || true)"
[ -n "$bazel" ] || { echo "upgrade-base: needs bazelisk (or bazel) on PATH" >&2; exit 1; }

src="$dest/src"
rm -rf "$dest"
mkdir -p "$src"
git archive --format=tar "$sha" | tar -x -C "$src"
# This checkout's own Bazel setup, so the old tree builds through the same
# cache and workers. Copies: each is small, and none is committed.
[ ! -f user.bazelrc ] || cp user.bazelrc "$src/"
if [ -d tools ]; then
    mkdir -p "$src/tools"
    [ ! -f tools/bazel ] || cp tools/bazel "$src/tools/bazel"
    [ ! -d tools/barnburner ] || cp -R tools/barnburner "$src/tools/barnburner"
fi

(
    cd "$src"
    "$bazel" build --lockfile_mode=error "$@" //crates/clax-worker:bundle //web:dist
    # The target configuration's outputs: //web:dist is also built for the
    # exec configuration (bazel-out/<platform>-opt-exec-…), which is left out.
    bundle="$("$bazel" cquery --lockfile_mode=error --output=files "$@" //crates/clax-worker:bundle 2>/dev/null | grep -v -- '-exec-' | sed -n 1p)"
    web="$("$bazel" cquery --lockfile_mode=error --output=files "$@" //web:dist 2>/dev/null | grep -v -- '-exec-' | sed -n 1p)"
    [ -d "$bundle" ] || { echo "upgrade-base: Bazel built no bundle directory ($bundle)" >&2; exit 1; }
    [ -d "$web" ] || { echo "upgrade-base: Bazel built no web UI directory ($web)" >&2; exit 1; }
    # -L: Bazel's outputs may be links into its output base; the copies
    # are plain files.
    cp -RL "$bundle" "$dest/worker"
    cp -RL "$web" "$dest/web-dist"
    cp crates/clax-worker/wrangler.jsonc "$dest/wrangler.jsonc"
    chmod -R u+w "$dest/worker" "$dest/web-dist"
    "$bazel" shutdown
)
echo "$sha" > "$dest/commit"
echo "$dest"
