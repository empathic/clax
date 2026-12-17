#!/usr/bin/env bash
# Turns this checkout's tree into the `unstable` branch's (docs/usage.md,
# "The unstable marketplace"): the Claude Code marketplace of a build of
# main, which .github/workflows/unstable.yml commits and pushes.
#
# Usage: make-unstable.sh <commit>
#
# <commit> is the full ID of the commit of main the build was made from; its
# prerelease `unstable-<commit>` must be published already. It
#   - pins every plugin's wrapper to that build (scripts/pin-release.sh
#     --build, which reads the prerelease's SHA256SUMS);
#   - names the marketplace `clax-unstable`, so it registers beside `clax`;
#   - takes `version` out of the marketplace's plugin entry and out of the
#     Claude Code plugin's manifest: Claude Code then takes the commit as the
#     plugin's version, and updates an installed plugin at every new one.
#
# The result is not a tree main's checks pass (scripts/check-version.sh
# wants the versions it removes), and is never merged anywhere.
#
# Environment: as scripts/pin-release.sh (GH_REPO, CLAX_RELEASE_BASE_URL).
set -euo pipefail
cd "$(dirname "$0")/.."
[ $# = 1 ] || { echo "usage: make-unstable.sh <commit>" >&2; exit 2; }
commit="$1"
[[ $commit =~ ^[0-9a-f]{40}$ ]] || { echo "make-unstable: '$commit' is not a full commit ID" >&2; exit 2; }
version="$(scripts/check-version.sh --print)"
scripts/pin-release.sh "v${version%%-*}" --build "$commit"
python3 - "$commit" <<'PY'
import json, pathlib, sys
commit = sys.argv[1]

def rewrite(path, change):
    p = pathlib.Path(path)
    data = json.loads(p.read_text())
    change(data)
    p.write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n")

def marketplace(m):
    m["name"] = "clax-unstable"
    m["description"] = f"Clax as built from main at {commit[:12]}: unreleased, and replaced at every push. " + m["description"]
    for plugin in m["plugins"]:
        plugin.pop("version", None)

rewrite(".claude-plugin/marketplace.json", marketplace)
rewrite("plugins/claude-code/.claude-plugin/plugin.json", lambda p: p.pop("version", None))
PY
echo "made the unstable marketplace of $commit"
