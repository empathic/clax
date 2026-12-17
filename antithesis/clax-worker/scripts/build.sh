#!/usr/bin/env bash
# Builds the Worker's image and the driver's, for linux/amd64.
#
#   scripts/build.sh
#
# The bundle and the web UI are built here, with Bazel, and staged for the
# image under build/antithesis-worker (git-ignored).
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
root="$(cd "$here/../.." && pwd)"
cd "$root"
bazel="$(command -v bazelisk || command -v bazel)"
"$bazel" build //crates/clax-worker:bundle //web:dist
bundle="$("$bazel" cquery --output=files //crates/clax-worker:bundle 2>/dev/null | head -1)"
# The target's own configuration, not the one tools are built in.
dist="$("$bazel" cquery --output=files //web:dist 2>/dev/null | grep -v -- '-exec' | head -1)"
ctx="$root/build/antithesis-worker"
rm -rf "$ctx"
mkdir -p "$ctx"
cp -R "$bundle" "$ctx/bundle"
cp -R "$dist" "$ctx/web-dist"
chmod -R u+w "$ctx"
cp crates/clax-worker/package.json crates/clax-worker/pnpm-lock.yaml crates/clax-worker/pnpm-workspace.yaml \
   crates/clax-worker/wrangler.jsonc "$here/sut/config.mjs" "$ctx/"
docker build --platform linux/amd64 -f "$here/sut/Dockerfile" -t clax-worker:antithesis "$ctx"
docker build --platform linux/amd64 -f "$root/antithesis/clax-fleet/driver/Dockerfile" \
  -t clax-fleet-driver:antithesis "$root/antithesis/clax-fleet"
