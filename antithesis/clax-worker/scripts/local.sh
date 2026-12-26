#!/usr/bin/env bash
# The local loop: runs the Worker's workload without faults and leaves its
# evidence in a fresh directory.
#
#   scripts/local.sh [seconds of workload, default 180] [eventually after seconds]
#
# With a second argument, the driver runs its eventually after that long
# and exits 0; without it, the eventually is off. Prints the assertions
# that would fail in a run.
set -euo pipefail
secs="${1:-180}"
eventually="${2:-}"
here="$(cd "$(dirname "$0")/.." && pwd)"
root="$(cd "$here/../.." && pwd)"
out="$root/target/antithesis/worker-local-$(date -u +%Y%m%dT%H%M%S)"
mkdir -p "$out"
COVERAGE=1 "$here/scripts/build.sh" > "$out/build.log" 2>&1
cd "$here/config"
export COMPOSE_FILE=docker-compose.yaml:docker-compose.local.yaml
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
docker compose stop
docker compose ps -a --format '{{.Name}} {{.Status}}' > "$out/ps.txt"
docker compose logs --no-color > "$out/compose.log" 2>&1
docker compose cp driver:/tmp/sdk.jsonl "$out/sdk.jsonl"
cat "$out/ps.txt"
echo "== assertions that would fail in a run"
jq -rs '[.[].antithesis_assert // empty] | group_by(.message)[]
  | select(if .[0].assert_type == "sometimes" then any(.hit and .condition) | not
           else any(.hit and (.condition | not)) or (.[0].must_hit and (any(.hit) | not)) end)
  | "\(.[0].display_type)\t\(.[0].message)"' "$out"/sdk.jsonl
echo "== evidence: $out"
