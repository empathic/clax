#!/usr/bin/env bash
# Checks a built binary: it reports "clax <version>" and names its build
# commit, its bundled SQLite was built with the flags in .cargo/config.toml,
# it serves the embedded web UI, and the launcher it installs for the Chrome
# extension's native host pins this version. Uses a scratch home, browser
# directory and port the kernel picks.
# Usage: smoke-release-binary.sh <binary> <version>
set -euo pipefail
[ $# = 2 ] || { echo "usage: smoke-release-binary.sh <binary> <version>" >&2; exit 2; }
bin="$1" version="$2"
got="$("$bin" --version | sed -n 1p)"
[ "$got" = "clax $version" ] || { echo "$bin reports '$got', not 'clax $version'" >&2; exit 1; }
# A release names the commit it was built from, never `unknown`.
commit="$("$bin" version --verbose | sed -n 2p)"
printf '%s\n' "$commit" | grep -xE 'commit [0-9a-f]{7,64}' >/dev/null || { echo "$bin names no build commit ('$commit')" >&2; exit 1; }
# SQLite embeds its compile options as strings (`PRAGMA compile_options`).
# A shared page cache (ENABLE_MEMORY_MANAGEMENT) would serialise the store's
# readers; MEMSTATUS must be off.
options="$(LC_ALL=C tr -c '[:print:]' '\n' < "$bin" | grep -xE 'ENABLE_MEMORY_MANAGEMENT|DEFAULT_MEMSTATUS=[01]' | sort -u || true)"
[ "$options" = "DEFAULT_MEMSTATUS=0" ] || {
    echo "$bin bundles SQLite built with the wrong options (want DEFAULT_MEMSTATUS=0 and no ENABLE_MEMORY_MANAGEMENT), found: ${options:-none}" >&2
    exit 1
}
scratch="$(mktemp -d)"
export HOME="$scratch" CLAX_HOME="$scratch/home" CLAX_CODEX_BIN="" CLAX_NATIVE_HOST_DIRS="chrome=$scratch/chrome"
unset CLAX_CONFIG_DIR CLAX_BIN
mkdir "$scratch/chrome"
cleanup() { "$bin" stop >/dev/null 2>&1 || true; rm -rf "$scratch"; }
trap cleanup EXIT
info="$("$bin" serve --json --port 0)"
port="$(printf '%s' "$info" | python3 -c 'import json, sys; print(json.load(sys.stdin)["port"])')"
# The gallery at / needs a signed-in browser, but the UI's files under
# /_clax/ need no credential, and web/dist holds none until the web build
# runs. bridge.js is the one every artifact page loads.
type="$(curl -fsS -o /dev/null -w '%{content_type}' "http://127.0.0.1:$port/_clax/bridge.js")" || type=""
case "$type" in
    text/javascript*) ;;
    *) echo "$bin does not serve the embedded web UI: GET /_clax/bridge.js answered '${type:-an error}' (was web/dist built before cargo build --release?)" >&2; exit 1 ;;
esac
# A release is built from sources that still pin the release before it; the
# launchers it installs must pin the binary's own version all the same.
"$bin" extension install > /dev/null
pin="$("$CLAX_HOME/extension/host/ensure-clax.sh" pinned-version)"
[ "$pin" = "$version" ] || { echo "$bin installed a native host launcher that pins '$pin', not '$version'" >&2; exit 1; }
status="$("$bin" extension status)"
printf '%s\n' "$status" | grep -x 'native host launcher: current' > /dev/null || { echo "$bin does not call the launcher it installed current: $status" >&2; exit 1; }
# With this binary named, as `clax init` does, that launcher runs it.
"$bin" bin set "$(cd "$(dirname "$bin")" && pwd)/${bin##*/}" > /dev/null
got="$("$CLAX_HOME/extension/host/ensure-clax.sh" exec --version | sed -n 1p)"
[ "$got" = "clax $version" ] || { echo "$bin's native host launcher runs '$got', not 'clax $version'" >&2; exit 1; }
echo "ok: $bin is clax $version, bundles SQLite with the store's options, serves the embedded web UI, and installs launchers that pin $version"
