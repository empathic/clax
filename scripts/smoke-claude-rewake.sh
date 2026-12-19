#!/usr/bin/env bash
# Smoke test of the Claude Code plugin's follower Stop hook (an asyncRewake
# hook: docs/contract.md, "Notices") against the real `claude` CLI, with a
# scripted stand-in for the model. Not a quality gate: run it by hand after a
# change to the hook, the wrapper's follow mode, or the wake block.
#
# Needs `claude` (2.1.333 or later), `tmux`, `python3` and `curl` on PATH; no
# login. Everything lives in a scratch directory: a CLAX_HOME with a daemon
# on a free port (never the owner's daemon or ~/.clax), and a
# CLAUDE_CONFIG_DIR holding the first-run settings (the scratch working
# directory trusted, the watch tool allowed), so the owner's ~/.claude is
# never read or written. `claude` runs the checkout's plugin (--plugin-dir
# plugins/claude-code) in a detached tmux session on a private socket,
# pointed at scripts/fake-anthropic.py in its rewake mode: the fake model
# calls `watch` on a page the script published, says "Watching." and ends its
# turn; a turn that starts with a comment notice it answers "Woken.".
#
# It checks, in order:
#   1. the watch result's `wake` has via "hook" and says to start nothing;
#   2. with the turn over, a follower follows the session (the daemon's push
#      for it is available) though the model started none;
#   3. a comment sent to the idle session starts a turn, whose prompt is the
#      comment's notice as Stop hook feedback;
#   4. hooks.log records that follower's end as `follow outcome=woke`;
#   5. after the woken turn, a follower follows the session again;
#   6. when the session ends, so does its follower.
#
# The waits are bounded by wait_for's hang guard alone. The EXIT trap kills
# the tmux server, the fake API and the scratch daemon.
#
# Usage: scripts/smoke-claude-rewake.sh [scratch-dir]
# CLAX_TEST_BIN=<path> uses that clax instead of building one.
set -euo pipefail
cd "$(dirname "$0")/.."
REPO="$PWD"
SCRATCH="${1:-${TMPDIR:-/tmp}/clax-smoke-claude-rewake}"
SCRATCH="$(mkdir -p "$SCRATCH" && cd "$SCRATCH" && pwd -P)"
export CLAX_HOME="$SCRATCH/home"
unset CLAX_PORT
export CLAX_NO_OPEN=1
BIN="${CLAX_TEST_BIN:-$REPO/target/debug/clax}"
case "$BIN" in /*) ;; *) BIN="$REPO/$BIN" ;; esac
# shellcheck source=scripts/lib/wait.sh
. scripts/lib/wait.sh
CWD="$SCRATCH/cwd"
CONFIG="$SCRATCH/claude"
LOG="$SCRATCH/requests.jsonl"
PANES="$SCRATCH/panes"
SOCK="clax-smoke-rewake-$$"
KEY="sk-ant-fake"
FAKE_PID=""
DAEMON_PID=""

die() { echo "smoke: FAIL: $1" >&2; exit 1; }
# shellcheck disable=SC2329 # run by the EXIT trap
cleanup() {
    tmux -L "$SOCK" kill-server >/dev/null 2>&1 || true
    if [ -n "$FAKE_PID" ]; then
        kill "$FAKE_PID" >/dev/null 2>&1 || true
        wait "$FAKE_PID" 2>/dev/null || true
    fi
    "$BIN" stop >/dev/null 2>&1 || true
    [ -n "$DAEMON_PID" ] && kill "$DAEMON_PID" >/dev/null 2>&1 || true
}
trap cleanup EXIT

for c in claude tmux python3 curl; do command -v "$c" >/dev/null || die "$c is not on PATH"; done
REAL_HOME="$(cd "$HOME/.clax" 2>/dev/null && pwd -P || true)"
[ -n "$REAL_HOME" ] && [ "$CLAX_HOME" = "$REAL_HOME" ] && die "the scratch CLAX_HOME resolves to ~/.clax"
REAL_CLAUDE="$(cd "$HOME/.claude" 2>/dev/null && pwd -P || true)"
[ -n "$REAL_CLAUDE" ] && [ "$CONFIG" = "$REAL_CLAUDE" ] && die "the scratch CLAUDE_CONFIG_DIR resolves to ~/.claude"

if [ -z "${CLAX_TEST_BIN:-}" ]; then
    echo "smoke: building clax"
    cargo build -q -p clax-cli
fi
rm -rf "$CLAX_HOME" "$CWD" "$CONFIG" "$PANES" "$LOG" "$SCRATCH/watch.id" "$SCRATCH/ask.unwatched" \
    "$SCRATCH/rewake.mode" "$SCRATCH/fake.port" "$SCRATCH/fake.err"
mkdir -p "$CLAX_HOME" "$CWD" "$CONFIG" "$PANES"
: > "$LOG"
: > "$SCRATCH/rewake.mode"
echo "smoke: $(claude --version), $("$BIN" --version)"

# A free port, outside the ports the owner's daemons use.
PORT=""
for _ in 1 2 3 4 5; do
    P="$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1]); s.close()')"
    case "$P" in 7480|7481|7490) ;; *) PORT="$P"; break ;; esac
done
[ -n "$PORT" ] || die "no free port found"
printf '[serve]\nport = %s\n' "$PORT" > "$CLAX_HOME/config.toml"
"$BIN" serve >/dev/null || die "the scratch daemon did not start"
[ -f "$CLAX_HOME/daemon.json" ] || die "the scratch daemon wrote no daemon.json"
json_field() { python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))[sys.argv[2]])' "$1" "$2"; }
TOKEN="$(json_field "$CLAX_HOME/daemon.json" token)"
DAEMON_PID="$(json_field "$CLAX_HOME/daemon.json" pid)"
BASE="http://127.0.0.1:$(json_field "$CLAX_HOME/daemon.json" port)"
echo "smoke: scratch daemon at $BASE (CLAX_HOME=$CLAX_HOME)"
api() { curl -fsS --noproxy '*' -H "Authorization: Bearer $TOKEN" "$@"; }

# The page the session watches.
AID="$(api -X POST -H 'content-type: application/json' \
    -d '{"title": "Rewake Smoke", "contract": "clax@1.0", "files": {"index.html": {"content": "<!doctype html><title>Rewake Smoke</title><p>One paragraph.</p>", "encoding": "utf8"}}}' \
    "$BASE/api/artifacts" | python3 -c 'import json,sys; print(json.load(sys.stdin)["artifact"]["id"])')" \
    || die "could not publish the page"
echo "$AID" > "$SCRATCH/watch.id"
echo "smoke: the session watches $AID"

python3 "$REPO/scripts/fake-anthropic.py" "$SCRATCH" > "$SCRATCH/fake.port" 2> "$SCRATCH/fake.err" &
FAKE_PID=$!
wait_for "the fake Messages API's port" test -s "$SCRATCH/fake.port" || die "the fake Messages API did not start: $(cat "$SCRATCH/fake.err")"
FAKE="http://127.0.0.1:$(head -1 "$SCRATCH/fake.port")"
echo "smoke: fake Messages API at $FAKE"

# The first-run settings Claude Code reads from its config directory.
python3 - "$CONFIG" "$CWD" "$KEY" <<'EOF'
import json, sys
config, cwd, key = sys.argv[1:4]
json.dump({
    "hasCompletedOnboarding": True, "theme": "dark", "numStartups": 5,
    "customApiKeyResponses": {"approved": [key[-20:]], "rejected": []},
    "projects": {cwd: {"hasTrustDialogAccepted": True, "hasCompletedProjectOnboarding": True, "allowedTools": []}},
}, open(config + "/.claude.json", "w"))
# The fake model's watch call runs without a permission prompt.
json.dump({"permissions": {"allow": ["mcp__plugin_clax_clax__watch"]}}, open(config + "/settings.json", "w"))
EOF

pane() { tmux -L "$SOCK" capture-pane -p -t s 2>/dev/null || true; }
pane_has() { pane | grep -F -- "$1" >/dev/null; }
fail() { pane > "$PANES/s.txt"; die "$1 (pane in $PANES/s.txt, hooks.log in $CLAX_HOME/logs/hooks.log)"; }
# Whether `claude` shows its prompt; while it shows a first-run prompt the
# settings did not cover instead, answers it with Enter.
claude_ready() {
    if pane_has "shift+tab to cycle" || pane_has "? for shortcuts"; then return 0; fi
    if pane_has "trust" || pane_has "Press Enter"; then tmux -L "$SOCK" send-keys -t s Enter; fi
    return 1
}
RESULTS=()
pass() { echo "smoke: PASS: $1"; RESULTS+=("PASS: $1"); }

# What the requests logged after line $1 say of $2: `watch` prints the watch
# call's tool result; `notice` the text of a prompt that carries a comment
# notice; `turns` the number of the fake's end_turn answers to the session.
logged() {
    python3 - "$LOG" "$1" "$2" <<'EOF'
import json, sys
log, skip, what = sys.argv[1], int(sys.argv[2]), sys.argv[3]
def text(content):
    if isinstance(content, str):
        return content
    return "\n".join(text(b.get("content")) if b.get("type") == "tool_result" else b.get("text", "") for b in content or [])
turns = 0
for line in open(log).read().splitlines()[skip:]:
    r = json.loads(line)
    body = r.get("body") if isinstance(r.get("body"), dict) else {}
    if "AskUserQuestion" not in [t.get("name") for t in body.get("tools") or []]:
        continue
    turns += r.get("stop_reason") == "end_turn"
    for m in body.get("messages") or []:
        blocks = m.get("content") if isinstance(m.get("content"), list) else []
        for b in blocks:
            if what == "watch" and b.get("type") == "tool_result" and b.get("tool_use_id") == "toolu_smoke_watch":
                print(text(b.get("content")).replace("\n", " ")); sys.exit(0)
        if what == "notice" and m.get("role") == "user" and "[clax] New comment on" in text(m.get("content")):
            print(text(m.get("content"))); sys.exit(0)
if what == "turns":
    print(turns)
EOF
}
has() { [ -n "$(logged "$1" "$2")" ]; }
turns_reach() { [ "$(logged 0 turns)" -ge "$1" ]; }

# The live Claude Code session's `<Clax session ID> <harness session ID>`.
session() {
    api "$BASE/api/sessions?live=true" | python3 -c '
import json, sys
s = [x for x in json.load(sys.stdin)["sessions"] if x["harness"] == "claude"]
print(s[0]["id"], s[0]["harness_session_id"]) if s else print("")'
}
# Whether a follower of session $SID is connected, as the daemon sees it.
followed() { [ "$(api "$BASE/api/sessions/$SID" | python3 -c 'import json,sys; print(json.load(sys.stdin)["push"]["available"])')" = True ]; }
# The mark of the follower hook that follows the session now.
mark() { cat "$CLAX_HOME/run/rewake/claude-$HS" 2>/dev/null || true; }
# The PID in mark $1.
mark_pid() { echo "${1%%-*}"; }
# Whether the session's follower is another than the one with mark $1.
marked_anew() { local m; m="$(mark)"; [ -n "$m" ] && [ "$m" != "$1" ]; }

# ENABLE_TOOL_SEARCH=false: the plugin's MCP tools are offered to the model
# as they are, not deferred behind ToolSearch, so the fake model can call
# `watch`.
tmux -L "$SOCK" new-session -d -s s -x 160 -y 50 -c "$CWD" \
    env -u CLAUDECODE -u CLAUDE_CODE_ENTRYPOINT -u CLAUDE_CODE_SSE_PORT -u CLAUDE_CODE_SESSION_ID \
    -u AI_AGENT -u CLAUDE_PLUGIN_ROOT -u CLAUDE_PID \
    CLAUDE_CONFIG_DIR="$CONFIG" ANTHROPIC_BASE_URL="$FAKE" ANTHROPIC_API_KEY="$KEY" \
    CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1 DISABLE_AUTOUPDATER=1 ENABLE_TOOL_SEARCH=false \
    CLAX_HOME="$CLAX_HOME" CLAX_BIN="$BIN" CLAX_NO_OPEN=1 \
    claude --plugin-dir "$REPO/plugins/claude-code"
wait_for "claude's prompt" claude_ready || fail "claude showed no prompt"
tmux -L "$SOCK" send-keys -t s -l "Watch the page."
tmux -L "$SOCK" send-keys -t s Enter

# --- 1. The watch result says the hook wakes the session ---------------------
watched_or_not() { has 0 watch || [ -f "$SCRATCH/ask.unwatched" ]; }
wait_for "the session's watch of the page" watched_or_not || fail "the session never watched the page"
[ -f "$SCRATCH/ask.unwatched" ] && fail "the session did not watch the page: $(cat "$SCRATCH/ask.unwatched")"
WATCH="$(logged 0 watch)"
python3 - "$WATCH" <<'EOF' || fail "the watch result's wake is not the hook's: $WATCH"
import json, sys
w = json.loads(sys.argv[1])["wake"]
ok = w["when_idle"] is True and w["via"] == "hook" and w["sure"] is True
ok = ok and w["do"].startswith("Start nothing") and "follow_command" not in w
sys.exit(0 if ok else 1)
EOF
pass "1 the watch result's wake has via \"hook\" and says to start nothing"

# --- 2. With the turn over, a follower follows the session -------------------
wait_for "the end of the first turn" turns_reach 1 || fail "the first turn did not end"
read -r SID HS <<< "$(session)"
[ -n "${SID:-}" ] && [ -n "${HS:-}" ] || fail "no live Claude Code session registered"
wait_for "a follower of session $SID" followed || fail "no follower follows the idle session"
FIRST="$(mark)"
[ -n "$FIRST" ] || fail "the follower hook left no mark in $CLAX_HOME/run/rewake"
kill -0 "$(mark_pid "$FIRST")" 2>/dev/null || fail "the follower hook's process $(mark_pid "$FIRST") is not running"
pass "2 a follower follows the idle session (PID $(mark_pid "$FIRST")); the model started none"

# --- 3. A comment wakes the idle session -------------------------------------
FROM="$(wc -l < "$LOG")"
ANCHOR='{"kind":"element","selector":"p","quote":null,"prefix":null,"suffix":null,"html_hash":null,"rect":null,"custom_name":null,"file":"index.html"}'
TID="$(api -X POST "$BASE/api/artifacts/$AID/threads" \
    --form-string "anchor=$ANCHOR" \
    --form-string "body=Please add a second paragraph." \
    --form-string "version=1" \
    | python3 -c 'import json,sys; print(json.load(sys.stdin)["thread"]["id"])')" \
    || fail "could not create the thread"
api -X POST "$BASE/api/artifacts/$AID/threads/$TID/send" >/dev/null || fail "could not send thread $TID to the agent"
echo "smoke: comment sent on thread $TID; nothing is typed in the session"
wait_for "a turn started by the comment's notice" has "$FROM" notice || fail "the idle session was not woken"
NOTICE="$(logged "$FROM" notice)"
case "$NOTICE" in
    *"Stop hook"*"[clax] New comment on \"Rewake Smoke\""*"thread $TID"*) ;;
    *) fail "the woken turn's prompt is not the comment's notice as Stop hook feedback: $NOTICE" ;;
esac
pass "3 the comment started a turn in the idle session, its prompt the notice as Stop hook feedback"

# --- 4. hooks.log records the wake -------------------------------------------
woke_logged() { grep -q "agent=claude event=follow .*follow outcome=woke" "$CLAX_HOME/logs/hooks.log" 2>/dev/null; }
wait_for "the follower's line in hooks.log" woke_logged || fail "hooks.log has no follow outcome=woke line"
pass "4 hooks.log records the follower's end as follow outcome=woke"

# --- 5. After the woken turn, a follower follows again -----------------------
wait_for "a new follower's mark" marked_anew "$FIRST" || fail "no follower hook started after the woken turn"
wait_for "a follower of session $SID" followed || fail "no follower follows the session after the woken turn"
SECOND="$(mark)"
kill -0 "$(mark_pid "$SECOND")" 2>/dev/null || fail "the second follower's process $(mark_pid "$SECOND") is not running"
pass "5 a follower follows the session again (PID $(mark_pid "$SECOND"))"

# --- 6. The session's end ends its follower ----------------------------------
tmux -L "$SOCK" send-keys -t s -l "/exit"
tmux -L "$SOCK" send-keys -t s Enter
session_gone() { ! tmux -L "$SOCK" has-session -t s 2>/dev/null; }
wait_for "claude's exit" session_gone || fail "claude did not exit"
wait_for "the follower's end" gone "$(mark_pid "$SECOND")" || die "follower $(mark_pid "$SECOND") outlived its session"
pass "6 the session's end ended its follower"

echo "smoke: PASS (requests in $LOG, hooks.log in $CLAX_HOME/logs/hooks.log)"
