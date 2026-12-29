#!/usr/bin/env bash
# Builds, validates and launches the Worker's workload in Antithesis.
#
#   scripts/launch.sh <max compute hours> [more `snouty launch` options]
set -euo pipefail
hours="${1:?usage: launch.sh <max compute hours> [snouty launch options]}"
shift
here="$(cd "$(dirname "$0")/.." && pwd)"
root="$(cd "$here/../.." && pwd)"
"$here/scripts/build.sh"
snouty validate "$here/config" --timeout 5m
snouty launch --launcher basic_test --config "$here/config" \
  --test-name clax-worker \
  --fault-exclusions '^driver$' \
  --max-compute-hours "$hours" \
  --param attrs.workload=clax-worker \
  --param attrs.sut_commit="$(git -C "$root" rev-parse --short=12 HEAD)" \
  --param attrs.plugin_version=0.2.4 \
  "$@"
