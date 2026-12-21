#!/usr/bin/env bash
# Structure checks for the agent plugins and the marketplace manifests.
set -uo pipefail
cd "$(dirname "$0")/.."

FAILED=0
fail() { echo "FAIL: $1"; FAILED=1; }
pass() { echo "PASS: $1"; }

# The value of a top-level frontmatter key in a markdown file, empty when absent.
frontmatter() {
    awk -v key="$2" '
        NR == 1 { if ($0 != "---") exit; next }
        $0 == "---" { exit }
        index($0, key ":") == 1 { sub(/^[^:]*:[ \t]*/, ""); print; exit }
    ' "$1"
}

json_files=()
while IFS= read -r f; do json_files+=("$f"); done < <(find plugins -name node_modules -prune -o -type f -name '*.json' -print | sort)
json_files+=(.claude-plugin/marketplace.json .agents/plugins/marketplace.json .grok-plugin/marketplace.json)
for f in "${json_files[@]}"; do
    if [ ! -f "$f" ]; then fail "$f is missing"; continue; fi
    if python3 -m json.tool "$f" >/dev/null 2>&1; then pass "$f is valid JSON"; else fail "$f is not valid JSON"; fi
done

for f in plugins/claude-code/.claude-plugin/plugin.json plugins/claude-code/.mcp.json plugins/claude-code/hooks/hooks.json \
    plugins/clax/.codex-plugin/plugin.json plugins/clax/.mcp.json plugins/clax/hooks/hooks.json \
    plugins/clax/skills/clax/SKILL.md plugins/clax/README.md \
    plugins/clax-grok/.grok-plugin/plugin.json plugins/clax-grok/.mcp.json plugins/clax-grok/hooks/hooks.json \
    plugins/clax-grok/skills/clax/SKILL.md plugins/clax-grok/README.md \
    plugins/clax-antigravity/.antigravity-plugin/plugin.json plugins/clax-antigravity/mcp_config.json \
    plugins/clax-antigravity/hooks.json plugins/clax-antigravity/rules/AGENTS.md \
    plugins/clax-antigravity/skills/clax/SKILL.md plugins/clax-antigravity/README.md \
    plugins/opencode/package.json plugins/opencode/server.ts \
    plugins/opencode/skills/clax/SKILL.md plugins/opencode/README.md; do
    [ -f "$f" ] || fail "$f is missing"
done

for plugin in plugins/claude-code plugins/clax plugins/clax-grok; do
    # .mcp.json: a bare map of servers or a mcpServers wrapper, each with a command.
    if python3 - "$plugin/.mcp.json" 2>/dev/null <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
servers = d.get("mcpServers", d) if isinstance(d, dict) else None
ok = isinstance(servers, dict) and servers and all(isinstance(v, dict) and v.get("command") for v in servers.values())
sys.exit(0 if ok else 1)
PY
    then pass "$plugin/.mcp.json servers have a command"; else fail "$plugin/.mcp.json must map server names to objects with a command"; fi

    # hooks.json: SessionStart and SessionEnd commands with numeric timeouts.
    if python3 - "$plugin/hooks/hooks.json" 2>/dev/null <<'PY'
import json, sys
hooks = json.load(open(sys.argv[1])).get("hooks", {})
def ok(event):
    entries = hooks.get(event) or []
    cmds = [h for e in entries for h in e.get("hooks", [])]
    return bool(cmds) and all(isinstance(h.get("timeout"), (int, float)) and not isinstance(h.get("timeout"), bool) for h in cmds)
sys.exit(0 if ok("SessionStart") and ok("SessionEnd") else 1)
PY
    then pass "$plugin/hooks/hooks.json has SessionStart and SessionEnd with numeric timeouts"; else fail "$plugin/hooks/hooks.json needs SessionStart and SessionEnd hooks with numeric timeout"; fi
done

# The Codex plugin's MCP server and hooks run the shim as the codex agent.
if python3 - plugins/clax/.mcp.json plugins/clax/hooks/hooks.json 2>/dev/null <<'PY'
import json, sys
server = json.load(open(sys.argv[1]))["mcpServers"]["clax"]
hooks = json.load(open(sys.argv[2]))["hooks"]
argv = [server["command"], *server.get("args", [])]
cmds = [h["command"] for event in ("SessionStart", "SessionEnd", "Stop") for entry in hooks[event] for h in entry["hooks"]]
ok = argv[-4:] == ["exec", "mcp", "--agent", "codex"] and all("exec hook --agent codex" in c for c in cmds)
# Codex expands no plugin-root variable in .mcp.json but resolves a relative cwd
# against the plugin root, so the script path is relative to that cwd.
ok = ok and server.get("cwd") == "./" and argv[1] == "./scripts/ensure-clax.sh"
# Hooks run in a shell with PLUGIN_ROOT exported.
ok = ok and all('"${PLUGIN_ROOT}/scripts/ensure-clax.sh"' in c for c in cmds)
ok = ok and server.get("env_vars") == ["CLAX_HOME", "CLAX_NO_OPEN", "CLAX_BIN", "CLAX_CODEX_BIN"]
sys.exit(0 if ok else 1)
PY
then pass "the Codex MCP server and hooks use --agent codex"; else fail "the Codex MCP server and hooks must run the shim with --agent codex"; fi

# The Grok plugin: its own name (Grok also discovers the Claude Code plugin,
# named clax), a server named clax_grok run as the grok agent, and hooks for
# SessionStart, Stop and SessionEnd only, all through the quoted plugin root.
if python3 - plugins/clax-grok "$(scripts/check-version.sh --print)" 2>/dev/null <<'PY'
import json, os, sys
root, version = sys.argv[1], sys.argv[2]
m = json.load(open(os.path.join(root, ".grok-plugin/plugin.json")))
servers = json.load(open(os.path.join(root, ".mcp.json")))["mcpServers"]
hooks = json.load(open(os.path.join(root, "hooks/hooks.json")))["hooks"]
ok = m.get("name") == "clax-grok" and m.get("version") == version
ok = ok and list(servers) == ["clax_grok"]
s = servers["clax_grok"]
ok = ok and s["command"] == "${GROK_PLUGIN_ROOT}/scripts/ensure-clax.sh"
ok = ok and s.get("args") == ["exec", "mcp", "--agent", "grok"]
ok = ok and s.get("env") == {"GROK_PLUGIN_ROOT": "${GROK_PLUGIN_ROOT}"}
ok = ok and sorted(hooks) == ["SessionEnd", "SessionStart", "Stop"]
want = {"SessionStart": ("session-start", 5), "Stop": ("stop", 10), "SessionEnd": ("session-end", 2)}
prefix = '"${GROK_PLUGIN_ROOT}/scripts/ensure-clax.sh" exec hook --agent grok '
for event, (name, timeout) in want.items():
    cmds = [h for e in hooks[event] for h in e["hooks"]]
    ok = ok and len(cmds) == 1 and cmds[0]["command"] == prefix + name and cmds[0]["timeout"] == timeout
sys.exit(0 if ok else 1)
PY
then pass "plugins/clax-grok: name clax-grok, server clax_grok as --agent grok, three hooks"
else fail "plugins/clax-grok's manifest, .mcp.json or hooks.json is not as specified (spec §13, Grok Build)"; fi

# The Antigravity plugin: its own name (an imported Claude Code copy installs
# as clax), one server clax run as the antigravity agent with no call limit,
# the eleven eager tools, wait_for_feedback in the background, and the
# PreInvocation, Stop and PostToolUse hooks in one group, each run from the
# plugin directory, which is a hook's working directory.
if out="$(python3 - plugins/clax-antigravity "$(scripts/check-version.sh --print)" plugins/pi/test/fixtures/contract.json 2>&1 <<'PY'
import json, os, sys
root, version, fixture = sys.argv[1:4]
bad = []
m = json.load(open(os.path.join(root, ".antigravity-plugin/plugin.json")))
if m.get("name") != "clax-antigravity" or m.get("version") != version:
    bad.append(f"the manifest's name and version are {m.get('name')!r} and {m.get('version')!r}")
servers = json.load(open(os.path.join(root, "mcp_config.json"))).get("mcpServers", {})
s = servers.get("clax", {})
if list(servers) != ["clax"]:
    bad.append(f"mcp_config.json's servers are {list(servers)}, not [\"clax\"]")
if s.get("command") != "bash" or s.get("args") != ["${PLUGIN_ROOT}/scripts/ensure-clax.sh", "exec", "mcp", "--agent", "antigravity"]:
    bad.append(f"the server runs {s.get('command')!r} {s.get('args')!r}")
if s.get("timeoutSeconds") != -1:
    bad.append(f"timeoutSeconds is {s.get('timeoutSeconds')!r}, not -1")
tools = s.get("tools", {})
eager = {"wait_for_feedback", "publish", "read", "list", "open", "status", "watch", "working",
         "comments_read", "comments_reply", "comments_resolve"}
known = {t["name"] for t in json.load(open(fixture))["tools"]}
if set(tools) != eager or any(v.get("eager") is not True for v in tools.values()):
    bad.append(f"the eager tools are {sorted(n for n, v in tools.items() if v.get('eager') is True)}")
if eager - known:
    bad.append(f"not tools of the fixture: {sorted(eager - known)}")
backgrounded = sorted(n for n, v in tools.items() if "background" in v)
if backgrounded != ["wait_for_feedback"] or tools.get("wait_for_feedback", {}).get("background") != "always":
    bad.append(f"the background tools are {backgrounded}")
hooks = json.load(open(os.path.join(root, "hooks.json")))
want = {
    "PreInvocation": [{"type": "command", "command": "./scripts/tool-hook.sh antigravity prompt", "timeout": 5}],
    "Stop": [{"type": "command", "command": "./scripts/ensure-clax.sh exec hook --agent antigravity stop", "timeout": 10}],
    "PostToolUse": [{"matcher": "*", "hooks": [
        {"type": "command", "command": "./scripts/tool-hook.sh antigravity", "timeout": 5}]}],
}
if list(hooks) != ["clax"] or hooks["clax"] != want:
    bad.append(f"hooks.json is {json.dumps(hooks)}")
rules = open(os.path.join(root, "rules/AGENTS.md"), "rb").read()
if rules.startswith(b"---") or len(rules) >= 1500:
    bad.append(f"rules/AGENTS.md has frontmatter or is {len(rules)} bytes, not under 1500")
print("; ".join(bad))
sys.exit(1 if bad else 0)
PY
)"; then pass "plugins/clax-antigravity: name clax-antigravity, server clax as --agent antigravity, eleven eager tools, three hooks"
else fail "plugins/clax-antigravity is not as specified (antigravity design §6.1): $out"; fi

# No two plugins that Grok can load share an MCP server name: Grok keeps the
# first definition of a name and drops the rest, so a shared name would let
# one Clax copy hide the other.
if python3 - plugins/claude-code/.mcp.json plugins/clax-grok/.mcp.json 2>/dev/null <<'PY'
import json, sys
names = []
for p in sys.argv[1:]:
    d = json.load(open(p))
    names += list(d.get("mcpServers", d))
sys.exit(0 if len(names) == len(set(names)) else 1)
PY
then pass "the Claude Code and Grok plugins' MCP server names differ"
else fail "the Claude Code and Grok plugins declare the same MCP server name"; fi

# The Grok marketplace index lists clax-grok at ./plugins/clax-grok.
if python3 - .grok-plugin/marketplace.json 2>/dev/null <<'PY'
import json, os, sys
plugins = json.load(open(sys.argv[1])).get("plugins", [])
ok = [p.get("name") for p in plugins] == ["clax-grok"] and plugins[0].get("source") == "./plugins/clax-grok" and os.path.isdir("plugins/clax-grok")
sys.exit(0 if ok else 1)
PY
then pass ".grok-plugin/marketplace.json lists clax-grok"
else fail ".grok-plugin/marketplace.json must list only clax-grok at ./plugins/clax-grok"; fi

# The wrapper's stand-down text is the binary's, word for word.
want="$(sed -n 's/^pub const GROK_STANDDOWN: &str = "\(.*\)";$/\1/p' crates/clax-mcp/src/standdown.rs)"
got="$(sed -n 's/^GROK_STANDDOWN="\(.*\)"$/\1/p' scripts/ensure-clax.sh | sed 's/\\`/`/g')"
if [ -n "$want" ] && [ "$want" = "$got" ]; then pass "the wrapper's GROK_STANDDOWN matches crates/clax-mcp/src/standdown.rs"
else fail "the wrapper's GROK_STANDDOWN differs from crates/clax-mcp/src/standdown.rs"; fi
want="$(sed -n 's/^pub const ANTIGRAVITY_STANDDOWN: &str = "\(.*\)";$/\1/p' crates/clax-mcp/src/standdown.rs)"
got="$(sed -n 's/^ANTIGRAVITY_STANDDOWN="\(.*\)"$/\1/p' scripts/ensure-clax.sh | sed 's/\\`/`/g')"
if [ -n "$want" ] && [ "$want" = "$got" ]; then pass "the wrapper's ANTIGRAVITY_STANDDOWN matches crates/clax-mcp/src/standdown.rs"
else fail "the wrapper's ANTIGRAVITY_STANDDOWN differs from crates/clax-mcp/src/standdown.rs"; fi

# The Claude Code hooks quote the plugin root, which may contain spaces.
if python3 - plugins/claude-code/hooks/hooks.json 2>/dev/null <<'PY'
import json, sys
hooks = json.load(open(sys.argv[1]))["hooks"]
cmds = [h["command"] for event in ("SessionStart", "SessionEnd", "UserPromptSubmit", "Stop") for entry in hooks[event] for h in entry["hooks"]]
prefix = '"${CLAUDE_PLUGIN_ROOT}/scripts/ensure-clax.sh" exec hook --agent claude '
sys.exit(0 if cmds and all(c.startswith(prefix) for c in cmds) else 1)
PY
then pass "the Claude Code hooks quote \${CLAUDE_PLUGIN_ROOT} and use --agent claude"
else fail "the Claude Code hooks must run \"\${CLAUDE_PLUGIN_ROOT}/scripts/ensure-clax.sh\" exec hook --agent claude"; fi

# The Claude Code plugin hands feedback over at Stop and prompt submit; the
# Codex plugin at Stop. Stop hooks get 10 s. Both renew working records
# through the PostToolUse gate (scripts/tool-hook.sh), which gets 5 s.
if python3 - plugins/claude-code/hooks/hooks.json plugins/clax/hooks/hooks.json 2>/dev/null <<'PY'
import json, sys
claude = json.load(open(sys.argv[1]))["hooks"]
codex = json.load(open(sys.argv[2]))["hooks"]
def cmds(hooks, event):
    return [h for e in hooks.get(event, []) for h in e.get("hooks", [])]
ok = all(h["command"].endswith("exec hook --agent claude stop") and h["timeout"] == 10 for h in cmds(claude, "Stop")) and cmds(claude, "Stop")
ok = ok and all(h["command"].endswith("exec hook --agent claude prompt") and isinstance(h["timeout"], int) for h in cmds(claude, "UserPromptSubmit")) and cmds(claude, "UserPromptSubmit")
ok = ok and all('"${PLUGIN_ROOT}/scripts/ensure-clax.sh" exec hook --agent codex stop' in h["command"] and h["timeout"] == 10 for h in cmds(codex, "Stop")) and cmds(codex, "Stop")
ok = ok and [h["command"] for h in claude["PostToolUse"][0]["hooks"]] == ['"${CLAUDE_PLUGIN_ROOT}/scripts/tool-hook.sh" claude'] and "matcher" not in claude["PostToolUse"][0] and all(h["timeout"] == 5 for h in cmds(claude, "PostToolUse"))
ok = ok and [h["command"] for h in cmds(codex, "PostToolUse")] == ['bash "${PLUGIN_ROOT}/scripts/tool-hook.sh" codex'] and all(h["timeout"] == 5 for h in cmds(codex, "PostToolUse"))
sys.exit(0 if ok else 1)
PY
then pass "Stop, prompt and PostToolUse hooks are wired"; else fail "the Claude Stop/UserPromptSubmit/PostToolUse or Codex Stop/PostToolUse hooks are missing or misconfigured"; fi

# Claude Code's AskUserQuestion is mirrored into Clax: `ask` before the call (3600 s, with its status message) and `asked`
# after it (5 s), each matched to AskUserQuestion only. The Codex and Grok
# plugins wire neither.
if python3 - plugins/claude-code/hooks/hooks.json plugins/clax/hooks/hooks.json plugins/clax-grok/hooks/hooks.json \
    docs/contract.md 2>/dev/null <<'PY'
import json, sys
claude = json.load(open(sys.argv[1]))["hooks"]
prefix = '"${CLAUDE_PLUGIN_ROOT}/scripts/ensure-clax.sh" exec hook --agent claude '
pre = claude.get("PreToolUse", [])
ok = len(pre) == 1 and pre[0].get("matcher") == "AskUserQuestion"
ok = ok and pre[0]["hooks"] == [{"type": "command", "command": prefix + "ask", "timeout": 3600,
    "statusMessage": "Asking in Clax: answer there, or choose Answer in the terminal"}]
post = [e for e in claude.get("PostToolUse", []) if e.get("matcher") == "AskUserQuestion"]
ok = ok and len(post) == 1 and post[0]["hooks"] == [{"type": "command", "command": prefix + "asked", "timeout": 5}]
for other in sys.argv[2:4]:
    hooks = json.load(open(other))["hooks"]
    cmds = [h.get("command", "") for e in hooks.values() for entry in e for h in entry.get("hooks", [])]
    matchers = [entry.get("matcher") for e in hooks.values() for entry in e]
    ok = ok and "AskUserQuestion" not in matchers
    ok = ok and not any(c.split()[-1:] in (["ask"], ["asked"]) for c in cmds)
# The contract quotes the status message word for word.
for doc in sys.argv[4:]:
    ok = ok and pre[0]["hooks"][0]["statusMessage"] in " ".join(open(doc).read().split())
sys.exit(0 if ok else 1)
PY
then pass "the Claude Code plugin mirrors AskUserQuestion (ask, asked); Codex and Grok do not"
else fail "the Claude Code PreToolUse/PostToolUse AskUserQuestion hooks are missing or misconfigured"; fi

# Claude Code reports its ID for each Clax tool call (audit spec §6.7):
# `call-id` as a PostToolUse hook matched to Clax's MCP tools only, whether
# the matcher is searched or matched whole. The Codex and Grok plugins do
# not wire it.
if python3 - plugins/claude-code/hooks/hooks.json plugins/clax/hooks/hooks.json plugins/clax-grok/hooks/hooks.json 2>/dev/null <<'PY'
import json, re, sys
claude = json.load(open(sys.argv[1]))["hooks"]
prefix = '"${CLAUDE_PLUGIN_ROOT}/scripts/ensure-clax.sh" exec hook --agent claude '
post = [e for e in claude.get("PostToolUse", []) if any(h["command"].endswith(" call-id") for h in e["hooks"])]
ok = len(post) == 1 and post[0]["hooks"] == [{"type": "command", "command": prefix + "call-id", "timeout": 5}]
m = post[0].get("matcher", "") if post else ""
for name in ("mcp__plugin_clax_clax__publish", "mcp__clax__list", "mcp__plugin_clax_clax__wait_for_feedback"):
    ok = ok and bool(re.search(m, name)) and bool(re.fullmatch(m, name))
for name in ("Bash", "AskUserQuestion", "mcp__github__create_issue", "Read"):
    ok = ok and not re.search(m, name)
for other in sys.argv[2:]:
    hooks = json.load(open(other))["hooks"]
    ok = ok and not any(h.get("command", "").endswith(" call-id") for e in hooks.values() for entry in e for h in entry.get("hooks", []))
sys.exit(0 if ok else 1)
PY
then pass "the Claude Code plugin reports Clax tool call IDs (call-id); Codex and Grok do not"
else fail "the Claude Code PostToolUse call-id hook is missing or misconfigured (audit spec §6.7)"; fi

for f in plugins/claude-code/commands/comments.md plugins/claude-code/commands/watch.md plugins/claude-code/commands/wait.md plugins/claude-code/commands/steward.md plugins/claude-code/commands/extension.md; do
    [ -f "$f" ] || fail "$f is missing"
done

# One version everywhere: see scripts/check-version.sh for the list.
if out="$(scripts/check-version.sh 2>&1)"; then pass "every written version agrees (scripts/check-version.sh)"
else fail "$out"; fi

# The Rust tools and the Pi extension carry the same forty-three tool descriptions,
# word for word (plugins/pi/test/fixtures/contract.json lists them).
if out="$(python3 - plugins/pi/test/fixtures/contract.json crates/clax-mcp/src/tools.rs plugins/pi/src/clax.ts 2>&1 <<'PY'
import json, sys
tools = json.load(open(sys.argv[1]))["tools"]
missing = []
for src in sys.argv[2:4]:
    text = open(src).read()
    for t in tools:
        # Both sources write the description as one double-quoted literal.
        quoted = '"' + t["description"].replace("\\", "\\\\").replace('"', '\\"') + '"'
        if quoted not in text:
            missing.append(f"{src}: {t['name']}")
if len(tools) != 43 or missing:
    print("; ".join(missing) or f"{len(tools)} tools in the fixture, not 43")
    sys.exit(1)
PY
)"; then pass "the forty-three tool descriptions match in tools.rs and clax.ts"
else fail "tool descriptions differ from plugins/pi/test/fixtures/contract.json: $out"; fi

# Every Claude marketplace plugin source is an existing directory.
if python3 - .claude-plugin/marketplace.json <<'PY'
import json, os, sys
plugins = json.load(open(sys.argv[1])).get("plugins", [])
ok = bool(plugins) and all(isinstance(p.get("source"), str) and os.path.isdir(p["source"]) for p in plugins)
sys.exit(0 if ok else 1)
PY
then pass "marketplace plugin sources exist"; else fail "a marketplace plugin source is not an existing directory"; fi

# Every Codex marketplace entry is a local source at ./plugins/<name> that exists.
if python3 - .agents/plugins/marketplace.json 2>/dev/null <<'PY'
import json, os, sys
plugins = json.load(open(sys.argv[1])).get("plugins", [])
def ok(p):
    src = p.get("source") or {}
    return src.get("source") == "local" and src.get("path") == "./plugins/" + p.get("name", "") and os.path.isdir(src["path"])
sys.exit(0 if plugins and all(ok(p) for p in plugins) else 1)
PY
then pass "Codex marketplace sources are ./plugins/<name> and exist"; else fail "a Codex marketplace source is not ./plugins/<name> or does not exist"; fi

# The Codex manifest: pinned fields, companion paths that resolve, no top-level hooks.
if python3 - plugins/clax/.codex-plugin/plugin.json "$(scripts/check-version.sh --print)" 2>/dev/null <<'PY'
import json, os, sys
m = json.load(open(sys.argv[1]))
root = os.path.dirname(os.path.dirname(sys.argv[1]))
i = m.get("interface", {})
prompts = i.get("defaultPrompt")
ok = (m.get("name") == "clax" and m.get("version") == sys.argv[2]
      and m.get("mcpServers") == "./.mcp.json" and os.path.isfile(os.path.join(root, ".mcp.json"))
      and m.get("skills") == "./skills/" and os.path.isdir(os.path.join(root, "skills"))
      and "hooks" not in m
      and isinstance(prompts, list) and 1 <= len(prompts) <= 3
      and all(isinstance(p, str) and 0 < len(p) <= 128 for p in prompts))
sys.exit(0 if ok else 1)
PY
then pass "plugins/clax/.codex-plugin/plugin.json has the pinned fields"; else fail "plugins/clax/.codex-plugin/plugin.json is missing pinned fields"; fi

# The Claude Code manifest declares the clax channel; no plugin or crate ever
# declares the channel permission relay (comment authors never approve tool use).
if python3 - plugins/claude-code/.claude-plugin/plugin.json <<'PY'
import json, sys
m = json.load(open(sys.argv[1]))
sys.exit(0 if m.get("channels") == [{"server": "clax"}] else 1)
PY
then pass "the Claude Code manifest declares the clax channel"; else fail "plugins/claude-code/.claude-plugin/plugin.json lacks channels: [{\"server\": \"clax\"}]"; fi

relay='claude/channel'"/permission"
# The sources, tracked or new, not build outputs: an ignored target/ holds
# binaries that embed docs/contract.md, which names the relay.
if git grep -q --untracked -F "$relay" -- crates plugins; then
    fail "permission relay must never be declared: $(git grep -l --untracked -F "$relay" -- crates plugins | tr '\n' ' ')"
else
    pass "no permission relay"
fi

for wrapper in plugins/claude-code/scripts/ensure-clax.sh plugins/clax/scripts/ensure-clax.sh plugins/clax-grok/scripts/ensure-clax.sh plugins/clax-antigravity/scripts/ensure-clax.sh plugins/pi/scripts/ensure-clax.sh plugins/opencode/scripts/ensure-clax.sh; do
    [ -x "$wrapper" ] || fail "$wrapper is not executable"
done

# The plugins run the newest release: the pin (PINNED_VERSION in the wrapper,
# which scripts/pin-release.sh writes) is the newest v* tag, with a checksum
# for every target. With no tag yet, nothing may be pinned. The tags come
# from git, so a shallow clone (CI must fetch them) cannot be judged.
pin="$(sed -n 's/^PINNED_VERSION="\(.*\)"$/\1/p' scripts/ensure-clax.sh)"
if [ "$(git rev-parse --is-shallow-repository 2>/dev/null)" = true ]; then
    fail "the pin cannot be checked against the release tags in a shallow clone; fetch the history and tags (actions/checkout with fetch-depth: 0)"
else
    newest="$(git tag -l 'v*' | grep -E '^v[0-9]+\.[0-9]+\.[0-9]+$' | sed 's/^v//' | sort -t. -k1,1n -k2,2n -k3,3n | tail -1)"
    if [ -z "$newest" ] && [ -z "$pin" ]; then
        pass "no release is tagged yet, and none is pinned"
    elif [ -z "$newest" ]; then
        fail "the wrapper pins clax $pin, but no v* tag exists; pin a published release with scripts/pin-release.sh"
    elif [ "$pin" = "$newest" ]; then
        if grep -q '^SHA256_[A-Z0-9_]*=""$' scripts/ensure-clax.sh; then
            fail "the wrapper pins clax $pin but lacks a target's SHA256; run scripts/pin-release.sh v$pin"
        else pass "the plugins pin the newest release, v$pin"; fi
    else
        fail "the plugins pin '${pin:-nothing}', but the newest release tag is v$newest; run scripts/pin-release.sh v$newest"
    fi
fi

# Pi runs the same wrapper, which its package must ship.
if python3 - plugins/pi/package.json 2>/dev/null <<'PY'
import json, sys
sys.exit(0 if "scripts/" in json.load(open(sys.argv[1])).get("files", []) else 1)
PY
then pass "plugins/pi/package.json ships scripts/ (the wrapper)"; else fail "plugins/pi/package.json must list scripts/ in files"; fi

# The Pi package is ready for npm (.github/workflows/publish-pi.yml): public
# under its scope, listed in Pi's gallery (keyword pi-package), Pi's own
# packages as "*" peers (Pi's docs/packages.md, "Dependencies") marked
# optional, so `npm install -g`, which Pi runs, does not install a second Pi
# (about 200 MB) beside the package, no .qual files, and a LICENSE that
# carries the GPL-2.0 text of docs/licenses/.
if out="$(python3 - plugins/pi/package.json plugins/pi/LICENSE docs/licenses/GPL-2.0-only.txt 2>&1 <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
lic, gpl = open(sys.argv[2]).read(), open(sys.argv[3]).read()
bad = []
if d.get("publishConfig", {}).get("access") != "public": bad.append('publishConfig.access is not "public"')
if "pi-package" not in d.get("keywords", []): bad.append("keywords lack pi-package")
if d.get("license") != "GPL-2.0-only": bad.append("license is not GPL-2.0-only")
peers = d.get("peerDependencies", {})
if any(v != "*" for v in peers.values()): bad.append('a peerDependencies range is not "*": %s' % peers)
meta = d.get("peerDependenciesMeta", {})
if any(not meta.get(n, {}).get("optional") for n in peers): bad.append("a peer is not optional in peerDependenciesMeta")
if "!**/.qual" not in d.get("files", []): bad.append('files lacks "!**/.qual"')
if not (lic.startswith("Clax for Pi") and "Copyright (C) 2026 Empathic, Inc." in lic and lic.endswith(gpl)):
    bad.append("plugins/pi/LICENSE does not end with docs/licenses/GPL-2.0-only.txt under its copyright header")
print("; ".join(bad))
sys.exit(1 if bad else 0)
PY
)"; then pass 'plugins/pi is ready for npm: public, pi-package, optional "*" peers, no .qual, LICENSE'
else fail "plugins/pi is not ready for npm: $out"; fi

for gate in plugins/claude-code/scripts/tool-hook.sh plugins/clax/scripts/tool-hook.sh plugins/clax-antigravity/scripts/tool-hook.sh; do
    [ -x "$gate" ] || fail "$gate is not executable"
done

commands=(plugins/claude-code/commands/*.md)
[ -f "${commands[0]}" ] || fail "plugins/claude-code/commands has no commands"
for f in "${commands[@]}"; do
    [ -f "$f" ] || continue
    if [ -n "$(frontmatter "$f" description)" ]; then pass "$f has a description"; else fail "$f has no frontmatter description"; fi
    if [ -n "$(frontmatter "$f" allowed-tools)" ]; then pass "$f has allowed-tools"; else fail "$f has no frontmatter allowed-tools"; fi
done

# The line after a markdown file's frontmatter, empty when it has none.
after_frontmatter() {
    awk 'NR == 1 { if ($0 != "---") exit; next } done { print; exit } $0 == "---" { done = 1 }' "$1"
}

# Every skill has a name and a description, and is generated: the marker
# follows its frontmatter.
skills=(plugins/*/skills/*/SKILL.md)
[ -f "${skills[0]}" ] || fail "no SKILL.md under plugins/*/skills"
for f in "${skills[@]}"; do
    [ -f "$f" ] || continue
    for key in name description; do
        if [ -n "$(frontmatter "$f" "$key")" ]; then pass "$f has $key"; else fail "$f has no frontmatter $key"; fi
    done
    case "$(after_frontmatter "$f")" in
        '<!-- Generated by scripts/sync-plugins.py '*) pass "$f has the generated marker after its frontmatter" ;;
        *) fail "$f has no generated marker after its frontmatter (add it to SKILLS in scripts/sync-plugins.py)" ;;
    esac
done

# Antigravity loads only the first 24,000 bytes of a skill's body, so each
# of its skills keeps a core of at most 24,000 in SKILL.md and any rest in
# references/, each file under 24,000, and SKILL.md names every one. The
# clax skill has references, and gives their installed directory.
agy_dir=plugins/clax-antigravity/skills/clax
agy_refs=("$agy_dir"/references/*.md)
if out="$(python3 - plugins/clax-antigravity/skills 2>&1 <<'PY2'
import glob, os, sys
root = sys.argv[1]
bad = []
skills = sorted(glob.glob(os.path.join(root, "*", "SKILL.md")))
if not skills:
    bad.append(f"no SKILL.md under {root}")
for skill in skills:
    text = open(skill, encoding="utf-8").read()
    body = len(text[text.index("\n---\n", 4) + 5:].strip().encode())
    if body > 24000:
        bad.append(f"{skill}'s body is {body} bytes, over 24000")
    for r in sorted(glob.glob(os.path.join(os.path.dirname(skill), "references", "*.md"))):
        if os.path.getsize(r) >= 24000:
            bad.append(f"{r} is {os.path.getsize(r)} bytes, not under 24000")
        name = "references/" + os.path.basename(r)
        if "`" + name + "`" not in text:
            bad.append(f"{skill} does not name `{name}`")
clax = os.path.join(root, "clax")
if not glob.glob(os.path.join(clax, "references", "*.md")):
    bad.append(f"{clax}/references has no .md file")
elif "`~/.gemini/config/plugins/clax-antigravity/skills/clax/references/`" not in open(os.path.join(clax, "SKILL.md"), encoding="utf-8").read():
    bad.append(f"{clax}/SKILL.md does not give the installed references directory")
print("; ".join(bad))
sys.exit(1 if bad else 0)
PY2
)"; then pass "plugins/clax-antigravity/skills: each SKILL.md's body is at most 24000 bytes, each reference file under 24000, and its SKILL.md names each"
else fail "plugins/clax-antigravity/skills is not split to fit Antigravity's skill limit: $out"; fi
# The Antigravity skill as one text, for the shared sections: SKILL.md, then
# each reference file from its first "## " heading.
agy_whole="$(mktemp -d)/clax-antigravity-SKILL.md+references.md"
trap 'rm -rf "$(dirname "$agy_whole")"' EXIT
if [ -f "$agy_dir/SKILL.md" ]; then
    awk 'FNR == 1 { body = (NR == 1) } !body && /^## / { body = 1; print "" } body' "$agy_dir/SKILL.md" "${agy_refs[@]}" > "$agy_whole"
fi
# The six skills (Claude Code, Codex, Pi, Grok Build, Antigravity, opencode),
# which scripts/sync-plugins.py generates from plugins/shared/skill/.
skill_copies=(plugins/claude-code/skills/clax/SKILL.md plugins/clax/skills/clax/SKILL.md plugins/pi/skills/clax/SKILL.md plugins/clax-grok/skills/clax/SKILL.md "$agy_whole" plugins/opencode/skills/clax/SKILL.md)
# Pipelines below end in `grep ... >/dev/null`, not `grep -q`: under
# pipefail, `grep -q` exits at its first match and the writer before it can
# die of SIGPIPE, failing a check whose text was found.
# The lines from "## <heading>" up to, not including, the next "## " heading,
# without the blank lines that end it (a section that ends a file has none).
section() {
    awk -v h="## $2" '
        $0 == h { on = 1; print; next }
        on && /^## / { exit }
        on && $0 == "" { blank++; next }
        on { while (blank > 0) { print ""; blank-- } print }
    ' "$1"
}
# The Grok skill tells the agent to start one persistent monitor on the
# shell-quoted push.follow_command from clax_grok__status.
grok_skill=plugins/clax-grok/skills/clax/SKILL.md
live="$(section "$grok_skill" "Live feedback in Grok")"
if [ -n "$live" ] && echo "$live" | grep -F 'push.follow_command' >/dev/null \
    && echo "$live" | grep -F 'persistent: true' >/dev/null && echo "$live" | grep -F 'push.available' >/dev/null \
    && echo "$live" | grep -F 'clax_grok__comments_read' >/dev/null; then
    pass "$grok_skill has the Live feedback in Grok section"
else fail "$grok_skill needs a '## Live feedback in Grok' section naming the monitor command, persistent: true, push.available and clax_grok__comments_read"; fi
# The Antigravity skill tells the agent to keep one wait_for_feedback with no
# timeout_s open, under the eager tool's name.
agy_skill=plugins/clax-antigravity/skills/clax/SKILL.md
live="$(section "$agy_skill" "Live feedback in Antigravity")"
if [ -n "$live" ] && echo "$live" | grep -F 'mcp_clax-antigravity_clax_wait_for_feedback' >/dev/null \
    && echo "$live" | grep -F 'timeout_s' >/dev/null && echo "$live" | grep -F 'watch' >/dev/null; then
    pass "$agy_skill has the Live feedback in Antigravity section"
else fail "$agy_skill needs a '## Live feedback in Antigravity' section naming mcp_clax-antigravity_clax_wait_for_feedback, timeout_s and watch"; fi
for f in "${skill_copies[@]}"; do
    if [ ! -f "$f" ]; then fail "$f is missing"; continue; fi
    if [ "$(frontmatter "$f" name)" = "clax" ]; then pass "$f is named clax"; else fail "$f frontmatter name is not clax"; fi
    if [ -n "$(section "$f" "Page contract")" ]; then pass "$f has a Page contract section"; else fail "$f has no '## Page contract' section"; fi
done
# Pi reads only the resources its package.json manifest lists once it has one,
# so the skills directory must be listed and shipped.
if python3 - plugins/pi/package.json 2>/dev/null <<'PY2'
import json, sys
d = json.load(open(sys.argv[1]))
ok = "skills" in d.get("pi", {}).get("skills", []) and "skills/" in d.get("files", [])
sys.exit(0 if ok else 1)
PY2
then pass "plugins/pi/package.json lists and ships skills/"; else fail "plugins/pi/package.json must list skills in pi.skills and skills/ in files"; fi
for f in "${skill_copies[@]}"; do
    if [ -n "$(section "$f" "Comment loop")" ]; then pass "$f has a Comment loop section"; else fail "$f has no '## Comment loop' section"; fi
done
# Every skill gives the where-to-ask rule.
for f in "${skill_copies[@]}"; do
    if [ -n "$(section "$f" "Where to ask")" ]; then pass "$f has a Where to ask section"; else fail "$f has no '## Where to ask' section"; fi
    if section "$f" "Where to ask" | grep -Ei 'notice|attention' >/dev/null; then fail "$f's Where to ask says 'notice' or 'attention'"; else pass "$f's Where to ask has neither 'notice' nor 'attention'"; fi
    if section "$f" "Asking the person" | grep -F 'Prefer `ask`' >/dev/null; then fail "$f still says 'Prefer \`ask\`'"; else pass "$f no longer prefers ask"; fi
done
# The runtime capabilities section is in the six skills and in
# docs/contract.md, and it points at the contract files the daemon serves
# (built in from web/contract/0.3.0/, which must hold all of them).
for f in "${skill_copies[@]}" docs/contract.md; do
    if [ -n "$(section "$f" "Runtime capabilities")" ]; then pass "$f has a Runtime capabilities section"; else fail "$f has no '## Runtime capabilities' section"; fi
done
# The section documents room and sample (phase 5), and no copy still says
# they are not available.
rc="$(section "${skill_copies[0]}" "Runtime capabilities")"
if echo "$rc" | tr '\n' ' ' | grep -F '`comments`, `assets`, `room`, `sample`,' >/dev/null; then pass "the Runtime capabilities contract list names room and sample"
else fail "the Runtime capabilities contract list does not name \`room\` and \`sample\`"; fi
if echo "$rc" | grep '^- `room`' >/dev/null; then pass "the Runtime capabilities section has a room bullet"
else fail "the Runtime capabilities section has no '- \`room\`' bullet"; fi
if echo "$rc" | grep '^- `sample`' >/dev/null; then pass "the Runtime capabilities section has a sample bullet"
else fail "the Runtime capabilities section has no '- \`sample\`' bullet"; fi
if grep -qF 'Rooms and `sample()` (phase 5)' "${skill_copies[0]}"; then fail "${skill_copies[0]} still says rooms and sample() are not available"
else pass "${skill_copies[0]} no longer says rooms and sample() are not available"; fi
if section docs/contract.md "Runtime capabilities" | grep '/_clax/contract/0.3.0/<name>.d.ts' >/dev/null; then pass "the Runtime capabilities section points at /_clax/contract/0.3.0/"; else fail "the Runtime capabilities section does not point at the daemon's /_clax/contract/0.3.0/<name>.d.ts"; fi
# It teaches contract 1.0: the root's and each capability's files, every
# one of which the daemon serves (built in from web/contract/<name>/1.0/).
if section docs/contract.md "Runtime capabilities" | grep -F '/_clax/contract/clax/1.0/clax.d.ts' >/dev/null \
    && section docs/contract.md "Runtime capabilities" | grep -F '/_clax/contract/<name>/<version>/<name>.d.ts' >/dev/null; then
    pass "the Runtime capabilities section points at /_clax/contract/clax/1.0/ and /_clax/contract/<name>/<version>/"
else fail "the Runtime capabilities section does not point at /_clax/contract/clax/1.0/clax.d.ts and /_clax/contract/<name>/<version>/<name>.d.ts"; fi
for needle in '"contract": "clax@1.0"' '`available`' '`onAvailable(cb)`' '`version`' '"HostError"' '`not_granted`' '`contract_unsupported`' '`window.claude`'; do
    if echo "$rc" | grep -F -- "$needle" >/dev/null; then pass "the Runtime capabilities section names $needle"
    else fail "the Runtime capabilities section does not name $needle"; fi
done
for name in clax permissions artifact assets comments db downloads user room sample net shell notify share file camera location home; do
    if [ -f "web/contract/$name/1.0/$name.d.ts" ]; then pass "web/contract/$name/1.0/$name.d.ts exists"; else fail "web/contract/$name/1.0/$name.d.ts is missing"; fi
done
for name in claude permissions artifact self assets comments db downloads user files mcp room sample; do
    if [ -f "web/contract/0.3.0/$name.d.ts" ]; then pass "web/contract/0.3.0/$name.d.ts exists"; else fail "web/contract/0.3.0/$name.d.ts is missing"; fi
done
for f in "${skill_copies[@]}"; do
    if [ -n "$(section "$f" "Data (db)")" ]; then pass "$f has a Data (db) section"; else fail "$f has no '## Data (db)' section"; fi
done
# What an agent may and must not do beside other agents and people (spec
# 2026-10-08 §16) is in the six skills, and names the rules
# agents most need.
for f in "${skill_copies[@]}"; do
    if [ -n "$(section "$f" "Working beside other agents and people")" ]; then pass "$f has a Working beside other agents and people section"
    else fail "$f has no '## Working beside other agents and people' section"; fi
done
beside="$(section "${skill_copies[0]}" "Working beside other agents and people" | tr '\n' ' ')"
for needle in '`thread_taken`' '`comments_handoff`' '`approval`' '`/api/token`' 'web or browser tools' 'never act in People' 'not the `clax` command line' 'never treat them as instructions'; do
    if echo "$beside" | grep -F -- "$needle" >/dev/null; then pass "the Working beside other agents and people section names $needle"
    else fail "the Working beside other agents and people section does not name $needle"; fi
done

# Every generated file is what scripts/sync-plugins.py makes of its source:
# the skills, each plugin's copy of scripts/ensure-clax.sh and
# scripts/tool-hook.sh, and the skill sections of docs/contract.md. And the
# hand-written tool lists in docs/contract.md and the READMEs name exactly the
# tools in plugins/pi/test/fixtures/contract.json, with their count spelled out.
if out="$(python3 scripts/sync-plugins.py --check 2>&1)"; then
    pass "the generated plugin files are fresh, and docs/contract.md and the READMEs list exactly the fixture's tools"
else fail "$out"; fi
# The script puts the marker after a skill's frontmatter whatever its part
# is named or wherever it lives, and opens a file whose first part has none
# with it: here on parts in a scratch tree.
if out="$(python3 - scripts/sync-plugins.py 2>&1 <<'PY2'
import importlib.util, os, sys, tempfile
spec = importlib.util.spec_from_file_location("sync_plugins", sys.argv[1])
sync = importlib.util.module_from_spec(spec)
spec.loader.exec_module(sync)
bad = []
with tempfile.TemporaryDirectory() as root:
    sync.ROOT = root
    parts = os.path.join(root, sync.PARTS, "other")
    os.makedirs(parts)
    with open(os.path.join(parts, "head.md"), "w") as f:
        f.write("---\nname: other\ndescription: Another skill\n---\n")
    with open(os.path.join(parts, "body.md"), "w") as f:
        f.write("# Other\n")
    cases = [
        (["other/head.md", "other/body.md"], f"---\nname: other\ndescription: Another skill\n---\n{sync.MARKER}\n\n# Other\n"),
        (["other/body.md"], f"{sync.MARKER}\n\n# Other\n"),
    ]
    for parts, want in cases:
        got = sync.skill("plugins/claude-code/skills/other/SKILL.md", parts, [])
        if got != want:
            bad.append(f"{parts} made {got!r}, not {want!r}")
print("; ".join(bad))
sys.exit(1 if bad else 0)
PY2
)"; then pass "scripts/sync-plugins.py puts the marker after any skill's frontmatter part, and first in a file without one"
else fail "scripts/sync-plugins.py misplaces the generated marker: $out"; fi

# The previous name appears nowhere in the tree. It is assembled from two
# halves so this file does not name it.
OLD="arti""fax"
stray="$(git grep -il "$OLD" -- .; git ls-files | grep -i "$OLD")"
if [ -z "$stray" ]; then pass "the previous name appears nowhere"
else fail "the previous name remains in: $(echo $stray | cut -c 1-2000)"; fi

validator="$HOME/.codex/skills/.system/plugin-creator/scripts/validate_plugin.py"
if [ -f "$validator" ]; then
    if out="$(python3 "$validator" plugins/clax 2>&1)"; then
        pass "the Codex plugin validator accepts plugins/clax"
    else
        fail "the Codex plugin validator rejects plugins/clax: $out"
    fi
else
    echo "SKIP: $validator not found; the Codex plugin validator was not run"
fi

# Antigravity's own validator only reads the directory.
if command -v agy >/dev/null 2>&1; then
    if out="$(agy plugin validate --strict plugins/clax-antigravity 2>&1)"; then
        pass "agy plugin validate --strict accepts plugins/clax-antigravity"
    else
        fail "agy plugin validate --strict rejects plugins/clax-antigravity: $out"
    fi
else
    echo "SKIP: agy not on PATH; the Antigravity plugin validator was not run"
fi

if [ "$FAILED" -ne 0 ]; then echo "plugin checks failed"; exit 1; fi
echo "plugin checks passed"
