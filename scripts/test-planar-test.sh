#!/usr/bin/env bash
# Checks scripts/planar-test.sh with a fake `ssh` and no Planar: the command
# it sends, the archive on its stdin (one commit's files and the working
# tree's box script, no .git), its refusals, and that the box's script
# refuses a stage it does not know before installing anything.
set -euo pipefail
cd "$(dirname "$0")/.."
REPO="$PWD"
d="$(mktemp -d)"
trap 'rm -rf "$d"' EXIT
fails=0
ok() { echo "PASS: $1"; }
bad() { echo "FAIL: $1"; fails=1; }

# A scratch repository with one commit, holding the two scripts.
mkdir -p "$d/repo/scripts" "$d/bin"
cp scripts/planar-test.sh scripts/planar-box-test.sh "$d/repo/scripts/"
echo committed > "$d/repo/file.txt"
git -C "$d/repo" init -q
git -C "$d/repo" -c user.name=t -c user.email=t@example.com add -A
git -C "$d/repo" -c user.name=t -c user.email=t@example.com commit -q -m one
short="$(git -C "$d/repo" rev-parse --short HEAD)"
# Uncommitted work is not sent; the box script is, from the working tree.
echo uncommitted > "$d/repo/file.txt"
echo "# edited" >> "$d/repo/scripts/planar-box-test.sh"

# The fake ssh records its arguments, one per line, and its stdin.
cat > "$d/bin/ssh" <<EOF
#!/bin/sh
# \`ls --json\` answers the box list of FAKE_SSH_LS and records nothing.
case "\$*" in *"ls --json") printf '%s\n' "\${FAKE_SSH_LS:-[]}"; exit 0 ;; esac
for a in "\$@"; do printf '%s\n' "\$a"; done > "$d/args"
cat > "$d/stdin.tar"
[ -z "\${FAKE_SSH_OUT:-}" ] || printf '%s\n' "\$FAKE_SSH_OUT"
exit \${FAKE_SSH_EXIT:-0}
EOF
chmod +x "$d/bin/ssh"
run() { PATH="$d/bin:$PATH" PLANAR_SSH=fake-planar "$d/repo/scripts/planar-test.sh" "$@"; }

run > "$d/out" 2>&1 || bad "a plain run exits 0: $(cat "$d/out")"
want="$(printf '%s\n' -o BatchMode=yes fake-planar run --size l --timeout 60m \
    -l task=clax-test -l "rev=$short" -- \
    'mkdir -p clax && tar -x -C clax && cd clax && PLANAR_STAGE_TIMEOUT=40m bash scripts/planar-box-test.sh smoke queues')"
if [ "$(cat "$d/args")" = "$want" ]; then ok "the default run asks PLANAR_SSH for a size-l box and both stages"
else bad "the default command: $(tr '\n' ' ' < "$d/args")"; fi

mkdir "$d/x"
tar -x -C "$d/x" -f "$d/stdin.tar"
if [ "$(cat "$d/x/file.txt")" = committed ] && [ ! -e "$d/x/.git" ]; then ok "the archive holds the commit's files and no .git"
else bad "the archive's file.txt reads $(cat "$d/x/file.txt" 2>&1)"; fi
if [ "$(tail -n 1 "$d/x/scripts/planar-box-test.sh")" = "# edited" ]; then ok "the box script comes from the working tree"
else bad "the box script sent is the commit's"; fi

rm -f "$d/args"
run --size xl --timeout 20m --keep-on-failure rust > "$d/out" 2>&1 || bad "a run with options exits 0"
if grep -qx -- --keep-on-failure "$d/args" && grep -qx xl "$d/args" && grep -qx 20m "$d/args" &&
    [ "$(tail -n 1 "$d/args")" = "mkdir -p clax && tar -x -C clax && cd clax && PLANAR_STAGE_TIMEOUT=40m bash scripts/planar-box-test.sh rust" ]; then
    ok "--size, --timeout, --keep-on-failure and a stage reach the command"
else bad "options: $(tr '\n' ' ' < "$d/args")"; fi

rm -f "$d/args"
run --stage-timeout 15m rust > "$d/out" 2>&1 || bad "a run with --stage-timeout exits 0"
if [ "$(tail -n 1 "$d/args")" = "mkdir -p clax && tar -x -C clax && cd clax && PLANAR_STAGE_TIMEOUT=15m bash scripts/planar-box-test.sh rust" ]; then
    ok "--stage-timeout reaches the box's script as PLANAR_STAGE_TIMEOUT"
else bad "--stage-timeout: $(tail -n 1 "$d/args")"; fi

rm -f "$d/args"
run scripts crates:clax-store,clax-core bazel://scripts:planar_test crates:clax-cli > "$d/out" 2>&1 || bad "a run with every kind of stage exits 0"
if [ "$(tail -n 1 "$d/args")" = "mkdir -p clax && tar -x -C clax && cd clax && PLANAR_STAGE_TIMEOUT=40m bash scripts/planar-box-test.sh scripts crates:clax-store,clax-core bazel://scripts:planar_test crates:clax-cli" ]; then
    ok "scripts, crates: and bazel: stages reach the command in the order given"
else bad "stages: $(tail -n 1 "$d/args")"; fi

# The last line of stdout is the result: the commit, and what failed.
full="$(git -C "$d/repo" rev-parse HEAD)"
FAKE_SSH_OUT="planar-box-test: passed" run > "$d/out" 2> /dev/null || bad "a passing run exits 0"
if [ "$(tail -n 1 "$d/out")" = "planar-test: PASS $full" ]; then ok "a passing run ends with PASS and the commit"
else bad "a passing run's last line: $(tail -n 1 "$d/out")"; fi

rc=0
FAKE_SSH_EXIT=1 FAKE_SSH_OUT="$(printf '%s\n' "planar-box-test: failed: setup" "noise" "planar-box-test: failed: smoke crates:clax-store")" \
    run > "$d/out" 2> /dev/null || rc=$?
if [ "$rc" = 1 ] && [ "$(tail -n 1 "$d/out")" = "planar-test: FAIL $full smoke crates:clax-store" ] && grep -qx noise "$d/out"; then
    ok "a failing run shows the box's output and ends with FAIL, the commit and what the box said failed"
else bad "a failing run: exit $rc, last line: $(tail -n 1 "$d/out")"; fi

for pair in "124 timeout" "125 no-box" "123 box-died" "255 exit-255"; do
    rc=0
    FAKE_SSH_EXIT="${pair%% *}" run > "$d/out" 2> /dev/null || rc=$?
    if [ "$rc" = "${pair%% *}" ] && [ "$(tail -n 1 "$d/out")" = "planar-test: FAIL $full ${pair#* }" ]; then
        ok "exit ${pair%% *} with nothing from the box's script: the status is kept and the last line says ${pair#* }"
    else bad "exit ${pair%% *}: exit $rc, last line: $(tail -n 1 "$d/out")"; fi
done

# Memory held by running boxes: said when a box dies. The admission rule:
# with PLANAR_HOST_MEM_GIB no run is started that the host cannot hold.
boxes='[{"state":"running","mem_mib":16384},{"state":"sleeping","mem_mib":8192},{"state":"creating","mem_mib":8192},{"state":"stopped","mem_mib":16384}]'
rc=0
FAKE_SSH_EXIT=123 FAKE_SSH_LS="$boxes" run > "$d/out" 2> "$d/err" || rc=$?
if [ "$rc" = 123 ] && grep -q "running boxes now hold 24.0 GiB" "$d/err"; then
    ok "a box that died: the memory of the boxes running or being made is said, sleeping and stopped ones left out"
else bad "a box that died: exit $rc, stderr: $(cat "$d/err")"; fi
if grep -q "PLANAR_HOST_MEM_GIB is not set" "$d/err"; then ok "without PLANAR_HOST_MEM_GIB the run says that it does not check the host"
else bad "without PLANAR_HOST_MEM_GIB: stderr: $(cat "$d/err")"; fi

# 24 GiB held and a size-l box of 8: a host of 31 cannot hold it, one of 32 can.
rm -f "$d/args"
rc=0
PLANAR_HOST_MEM_GIB=31 FAKE_SSH_LS="$boxes" run > "$d/out" 2> "$d/err" || rc=$?
if [ "$rc" = 125 ] && [ ! -e "$d/args" ] && [ "$(tail -n 1 "$d/out")" = "planar-test: FAIL $full no-capacity" ] &&
    grep -q "hold 24.0 GiB of memory and a size-l box needs 8.0 more, over the host's 31 GiB" "$d/err"; then
    ok "a box the host cannot hold is not started: exit 125, no-capacity, and the sum on stderr"
else bad "over the host's memory: exit $rc, ran ssh: $([ -e "$d/args" ] && echo yes || echo no), last line: $(tail -n 1 "$d/out"), stderr: $(cat "$d/err")"; fi

PLANAR_HOST_MEM_GIB=32 FAKE_SSH_LS="$boxes" run > "$d/out" 2> "$d/err" || bad "a box the host can hold: the run exits 0"
if [ -e "$d/args" ] && [ "$(tail -n 1 "$d/out")" = "planar-test: PASS $full" ]; then
    ok "a box the host can just hold is started"
else bad "at the host's memory: last line: $(tail -n 1 "$d/out")"; fi

rm -f "$d/args"
rc=0
PLANAR_HOST_MEM_GIB=32 FAKE_SSH_LS="$boxes" run --size xl > "$d/out" 2> "$d/err" || rc=$?
if [ "$rc" = 125 ] && [ ! -e "$d/args" ]; then ok "the box's own size counts: a size-xl box is not started where a size-l one was"
else bad "a size-xl box on a 32 GiB host with 24 held: exit $rc"; fi

for pair in "8g l" "-1 l" "32 huge"; do
    rm -f "$d/args"
    rc=0
    PLANAR_HOST_MEM_GIB="${pair%% *}" run --size "${pair#* }" > "$d/out" 2>&1 || rc=$?
    if [ "$rc" = 2 ] && [ ! -e "$d/args" ]; then ok "refused, with no run: PLANAR_HOST_MEM_GIB=${pair%% *} and --size ${pair#* }"
    else bad "PLANAR_HOST_MEM_GIB=${pair%% *} --size ${pair#* }: exit $rc"; fi
done

rc=0
PLANAR_HOST_MEM_GIB=32 FAKE_SSH_LS="not json" run > "$d/out" 2>&1 || rc=$?
if [ "$rc" = 2 ]; then ok "refused when the box list cannot be read: the rule is not skipped"
else bad "an unreadable box list: exit $rc"; fi

rm -f "$d/args"
run --dry-run > "$d/out" 2>&1 || bad "--dry-run exits 0"
if [ ! -e "$d/args" ] && grep -qx fake-planar "$d/out"; then ok "--dry-run prints the command and runs no ssh"
else bad "--dry-run ran ssh or printed: $(cat "$d/out")"; fi

for args in "--stage-timeout" "--stage-timeout 15" "--stage-timeout 1h;id" "--stage-timeout \$(id)" "--rev nosuchrev" "--size l;x" "--timeout \$(id)" "deploy" "--rev" \
    "crates:" "crates:a;b" "crates:a,,b" "crates:\$(id)" "bazel:" "bazel://x;id" "bazel:\$(id)"; do
    rm -f "$d/args"
    rc=0
    # shellcheck disable=SC2086 # each case is words to split
    run $args > "$d/out" 2>&1 || rc=$?
    if [ "$rc" = 2 ] && [ ! -e "$d/args" ]; then ok "refused, with no ssh run: $args"
    else bad "exit $rc for: $args ($(cat "$d/out"))"; fi
done

rc=0
(cd "$d/x" && PATH=/usr/bin:/bin HOME="$d/x" bash scripts/planar-box-test.sh smoke deploy) > "$d/out" 2>&1 || rc=$?
if [ "$rc" = 2 ] && grep -q "unknown stage deploy" "$d/out" && [ ! -e "$d/x/.cargo" ]; then
    ok "the box script refuses an unknown stage before it installs anything"
else bad "the box script with an unknown stage: exit $rc, $(cat "$d/out")"; fi

rc=0
(cd "$d/x" && PATH=/usr/bin:/bin HOME="$d/x" PLANAR_STAGE_TIMEOUT=soon bash scripts/planar-box-test.sh rust) > "$d/out" 2>&1 || rc=$?
if [ "$rc" = 2 ] && grep -q "PLANAR_STAGE_TIMEOUT is a number" "$d/out" && [ ! -e "$d/x/.cargo" ]; then
    ok "the box script refuses a stage cap that is not a time, before it installs anything"
else bad "the box script with PLANAR_STAGE_TIMEOUT=soon: exit $rc, $(cat "$d/out")"; fi

rc=0
(cd "$d/x" && PATH=/usr/bin:/bin HOME="$d/x" bash scripts/planar-box-test.sh crates:) > "$d/out" 2>&1 || rc=$?
if [ "$rc" = 2 ] && grep -q "unknown stage crates:" "$d/out"; then ok "the box script refuses crates: with no crate"
else bad "the box script with an empty crates: stage: exit $rc, $(cat "$d/out")"; fi

cd "$REPO"
[ "$fails" = 0 ] || exit 1
echo "planar-test checks passed"
