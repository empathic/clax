#!/usr/bin/env bash
# Builds, validates and launches the workload in Antithesis.
#
#   scripts/launch.sh <max compute hours> [more `snouty launch` options]
#
# The hours are the caller's to pick, against the task's compute budget.
set -euo pipefail
hours="${1:?usage: launch.sh <max compute hours> [snouty launch options]}"
shift
here="$(cd "$(dirname "$0")/.." && pwd)"
root="$(cd "$here/../.." && pwd)"
"$here/scripts/build.sh"
snouty validate "$here/config" --timeout 5m
snouty launch --launcher basic_test --config "$here/config" \
  --test-name clax-fleet \
  --fault-tolerance high_availability \
  --fault-exclusions '^driver$' \
  --max-compute-hours "$hours" \
  --param attrs.workload=clax-fleet \
  --param attrs.sut_commit="$(git -C "$root" rev-parse --short=12 HEAD)" \
  --param attrs.plugin_version=0.2.4 \
  "$@"
