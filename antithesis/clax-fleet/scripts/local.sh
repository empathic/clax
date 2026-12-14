#!/usr/bin/env bash
# The local loop: runs the workload without faults, on the coverage builds,
# and leaves its evidence in a fresh directory.
#
#   scripts/local.sh [seconds of workload, default 180] [eventually after seconds]
#
# With a second argument, the driver runs its eventually after that long
# and exits 0; without it, the eventually is off. Prints the assertions
# that would fail in a run, and the coverage report's totals.
set -euo pipefail
secs="${1:-180}"
eventually="${2:-}"
here="$(cd "$(dirname "$0")/.." && pwd)"
root="$(cd "$here/../.." && pwd)"
out="$root/target/antithesis/local-$(date -u +%Y%m%dT%H%M%S)"
mkdir -p "$out"
COVERAGE=1 "$here/scripts/build.sh" > "$out/build.log" 2>&1
cd "$here/config"
export COMPOSE_FILE=docker-compose.yaml:docker-compose.coverage.yaml
export DRIVER_EVENTUALLY=off DRIVER_EVENTUALLY_AFTER_SECS=
if [ -n "$eventually" ]; then
  export DRIVER_EVENTUALLY=on DRIVER_EVENTUALLY_AFTER_SECS="$eventually"
fi
docker compose down -v > /dev/null 2>&1 || true
docker compose up -d
docker compose exec -T driver /opt/antithesis/test/v1/main/first_start_workload
timeout 600 sh -c 'until docker compose exec -T driver grep -qs antithesis_setup /tmp/sdk.jsonl; do sleep 2; done' || {
  docker compose logs driver | tail -40
  echo "setup complete never arrived; logs above" >&2
  exit 1
}
if [ -n "$eventually" ]; then
  # The driver exits once its eventually is done.
  timeout "$((eventually + 600))" sh -c 'while [ -n "$(docker compose ps -q --status running driver)" ]; do sleep 2; done'
else
  sleep "$secs"
fi
docker compose exec -T clax-0 sh -c 'curl -sS -m 5 localhost:7482/status | jq -c "{pod,running,failing}"' > "$out/status.txt" 2>&1 || true
docker compose exec -T clax-1 sh -c 'curl -sS -m 5 localhost:7482/status | jq -c "{pod,running,failing}"' >> "$out/status.txt" 2>&1 || true
docker compose stop
docker compose ps -a --format '{{.Name}} {{.Status}}' > "$out/ps.txt"
docker compose logs --no-color > "$out/compose.log" 2>&1
docker compose cp driver:/tmp/sdk.jsonl "$out/sdk.jsonl"
for s in clax-0 clax-1; do
  docker compose cp "$s:/coverage/$s/sdk.jsonl" "$out/sdk-$s.jsonl" 2>/dev/null || true
done
# The coverage counters, read with the toolchain's own llvm-cov.
docker run --rm --platform linux/amd64 -v config_coverage:/coverage --entrypoint sh clax-fleet:coverage -c \
  'cd /coverage && tar -cf - .' | tar -xf - -C "$out" 2>/dev/null || true
cat "$out/ps.txt"
echo "== assertions that would fail in a run"
jq -rs '[.[].antithesis_assert // empty] | group_by(.message)[]
  | select(if .[0].assert_type == "sometimes" then any(.hit and .condition) | not
           else any(.hit and (.condition | not)) or (.[0].must_hit and (any(.hit) | not)) end)
  | "\(.[0].display_type)\t\(.[0].message)"' "$out"/sdk*.jsonl
echo "== evidence: $out"
