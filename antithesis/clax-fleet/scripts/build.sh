#!/usr/bin/env bash
# Builds the workload's images: the instrumented clax-fleet and the driver.
# With COVERAGE=1, the local loop's builds: clax-fleet with llvm-cov
# counters, the driver without Antithesis instrumentation.
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
root="$(cd "$here/../.." && pwd)"
suffix="antithesis"
args=()
if [ -n "${COVERAGE:-}" ]; then
  suffix="coverage"
  args=(--build-arg COVERAGE=1)
fi
docker build --platform linux/amd64 -f "$here/sut/Dockerfile" \
  --build-arg CLAX_BUILD_COMMIT="$(git -C "$root" rev-parse HEAD)" \
  ${args[@]+"${args[@]}"} -t "clax-fleet:$suffix" "$root"
docker build --platform linux/amd64 -f "$here/driver/Dockerfile" \
  ${args[@]+"${args[@]}"} -t "clax-fleet-driver:$suffix" "$here"
