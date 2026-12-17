#!/usr/bin/env bash
# Pins the plugins to a published Clax release: fetches the release's
# SHA256SUMS and writes PINNED_VERSION and the four per-target SHA256 values
# into scripts/ensure-clax.sh, and with scripts/sync-plugins.py into every
# plugin's copy of it (the Claude Code, Codex, Grok Build, Antigravity and Pi
# plugins), so that the plugins download and run that release when neither
# CLAX_BIN nor the `bin` setting names a binary.
#
# Usage: pin-release.sh vX.Y.Z [--build <commit>]
#
# With --build, it pins a build of main instead (docs/usage.md, "The
# unstable marketplace"): the checksums come from the prerelease
# `unstable-<commit>`, whose archives carry version X.Y.Z, and PINNED_BUILD
# is written as <commit>. Without it PINNED_BUILD is written empty.
#
# It refuses a release newer than this checkout's version (the plugins'
# skills describe this checkout's clax), and a SHA256SUMS that does not list
# all four archives, clax-X.Y.Z-<target>.tar.gz. Files are written only once
# every value has been found. Version fields are not changed: the plugins'
# version is the checkout's (scripts/bump-version.sh), and a harness updates
# an installed plugin only when that version changes, so land the pin in the
# same push as the version it ships with (see docs/usage.md, "Releasing").
#
# Environment:
#   GH_REPO                 the GitHub repository whose releases to pin
#                           (default: empathic/clax), as gh reads it
#   CLAX_RELEASE_BASE_URL   release download base; SHA256SUMS comes from
#                           <base>/vX.Y.Z/SHA256SUMS (default: the GitHub
#                           releases of GH_REPO); for tests
set -euo pipefail
cd "$(dirname "$0")/.."
usage() { echo "usage: pin-release.sh vX.Y.Z [--build <commit>]" >&2; exit 2; }
build=""
case $# in
    1) ;;
    3) [ "$2" = --build ] || usage; build="$3" ;;
    *) usage ;;
esac
[[ -z $build || $build =~ ^[0-9a-f]{40}$ ]] || { echo "pin-release: '$build' is not a full commit ID" >&2; exit 2; }
tag="$1"
[[ $tag =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "pin-release: '$tag' is not a release tag (vX.Y.Z)" >&2; exit 2; }
version="${tag#v}"
checkout="$(scripts/check-version.sh --print)"
newest="$(printf '%s\n%s\n' "$version" "${checkout%%-*}" | sort -t. -k1,1n -k2,2n -k3,3n | tail -1)"
if [ "$version" != "${checkout%%-*}" ] && [ "$newest" = "$version" ]; then
    echo "pin-release: $tag is newer than this checkout ($checkout); pin it from a checkout at $version or later" >&2
    exit 1
fi
base="${CLAX_RELEASE_BASE_URL:-https://github.com/${GH_REPO:-empathic/clax}/releases/download}"
if [ -n "$build" ]; then url="$base/unstable-$build/SHA256SUMS"; else url="$base/$tag/SHA256SUMS"; fi
sums="$(mktemp)"
trap 'rm -f "$sums"' EXIT
code="$(curl -sSL --connect-timeout 10 --max-time 60 -o "$sums" -w '%{http_code}' "$url" 2>/dev/null)" \
    || { echo "pin-release: cannot download $url" >&2; exit 1; }
[ "$code" = 200 ] || { echo "pin-release: $url answered HTTP $code (is the release published?)" >&2; exit 1; }
python3 - "$version" "$sums" "$build" <<'PY'
import pathlib, re, sys
version, sums, build = sys.argv[1:4]

listed = {}
for line in pathlib.Path(sums).read_text().splitlines():
    parts = line.split()
    if len(parts) == 2 and re.fullmatch(r'[0-9a-f]{64}', parts[0]):
        listed[parts[1].lstrip("*")] = parts[0]
targets = {
    "AARCH64_APPLE_DARWIN": "aarch64-apple-darwin",
    "X86_64_APPLE_DARWIN": "x86_64-apple-darwin",
    "X86_64_UNKNOWN_LINUX_MUSL": "x86_64-unknown-linux-musl",
    "AARCH64_UNKNOWN_LINUX_MUSL": "aarch64-unknown-linux-musl",
}
values = {"PINNED_VERSION": version, "PINNED_BUILD": build}
for var, target in targets.items():
    name = f"clax-{version}-{target}.tar.gz"
    if name not in listed:
        sys.exit(f"pin-release: SHA256SUMS of {'unstable-' + build if build else 'v' + version} does not list {name}; nothing was changed")
    values[f"SHA256_{var}"] = listed[name]

wrapper = pathlib.Path("scripts/ensure-clax.sh")
text = wrapper.read_text()
for var, value in values.items():
    text, n = re.subn(rf'^{var}="[^"]*"$', f'{var}="{value}"', text, count=1, flags=re.M)
    if n != 1:
        sys.exit(f"pin-release: {wrapper} has no {var}=\"...\" line; nothing was changed")
wrapper.write_text(text)
for var, value in values.items():
    print(f"{var}={value}")
PY
python3 scripts/sync-plugins.py
echo "pinned clax $version${build:+ (build $build)} in scripts/ensure-clax.sh and the plugins' copies"
