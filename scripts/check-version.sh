#!/usr/bin/env bash
# Checks that every place a Clax version is written agrees: the manifests,
# both Cargo.lock files, the copies of ensure-clax.sh, the skills' tool
# blocks, and the clax-fleet image the Kubernetes overlays and
# docs/kubernetes.md name.
#   check-version.sh           exit 0 when they agree; print each one when not
#   check-version.sh v1.2.3    also require the tag to be v<version>
#   check-version.sh --print   print the version (after checking)
set -uo pipefail
cd "$(dirname "$0")/.." || exit 1
exec python3 - "$@" <<'PY'
import json, re, sys

def first(pattern, text):
    m = re.search(pattern, text, re.M)
    return m.group(1) if m else None

def load(path):
    with open(path) as f:
        return json.load(f)

cargo = open("Cargo.toml").read()
ws = re.search(r'^\[workspace\.package\]\s*$(.*?)(?=^\[|\Z)', cargo, re.M | re.S)
lock = open("Cargo.lock").read()
market = load(".claude-plugin/marketplace.json")
versions = {
    "Cargo.toml [workspace.package]": first(r'^version\s*=\s*"([^"]+)"', ws.group(1)) if ws else None,
    "plugins/claude-code/.claude-plugin/plugin.json": load("plugins/claude-code/.claude-plugin/plugin.json").get("version"),
    "plugins/clax/.codex-plugin/plugin.json": load("plugins/clax/.codex-plugin/plugin.json").get("version"),
    "plugins/clax-grok/.grok-plugin/plugin.json": load("plugins/clax-grok/.grok-plugin/plugin.json").get("version"),
    "plugins/clax-antigravity/.antigravity-plugin/plugin.json": load("plugins/clax-antigravity/.antigravity-plugin/plugin.json").get("version"),
    ".claude-plugin/marketplace.json version": market.get("version"),
    ".claude-plugin/marketplace.json plugins[clax]": next((p.get("version") for p in market.get("plugins", []) if p.get("name") == "clax"), None),
    "plugins/pi/package.json": load("plugins/pi/package.json").get("version"),
    "plugins/opencode/package.json": load("plugins/opencode/package.json").get("version"),
}
for path in ("scripts/ensure-clax.sh", "plugins/claude-code/scripts/ensure-clax.sh", "plugins/clax/scripts/ensure-clax.sh", "plugins/clax-grok/scripts/ensure-clax.sh", "plugins/clax-antigravity/scripts/ensure-clax.sh", "plugins/pi/scripts/ensure-clax.sh", "plugins/opencode/scripts/ensure-clax.sh"):
    versions[f"{path} CLAX_VERSION"] = first(r'^CLAX_VERSION="([^"]+)"', open(path).read())
for path in ("deploy/k8s/sqlite/kustomization.yaml",):
    versions[f"{path} newTag"] = first(r'^    newTag: "([^"]+)"', open(path).read())
kubernetes = open("docs/kubernetes.md").read()
versions["docs/kubernetes.md release manifests"] = first(r'/releases/download/v([0-9][0-9A-Za-z.-]*)/clax-fleet\.yaml', kubernetes)
images = re.findall(r'ghcr\.io/empathic/clax-fleet:([0-9][0-9A-Za-z.-]*)', kubernetes)
for i, v in enumerate(images or [None], 1):
    versions[f"docs/kubernetes.md image #{i}"] = v
for path in ("plugins/claude-code/skills/clax/SKILL.md", "plugins/clax/skills/clax/SKILL.md", "plugins/pi/skills/clax/SKILL.md", "plugins/clax-grok/skills/clax/SKILL.md", "plugins/clax-antigravity/skills/clax/SKILL.md", "plugins/opencode/skills/clax/SKILL.md"):
    versions[f"{path} tool block"] = first(r'^This is Clax plugin (\S+?)\.(?:\s|$)', open(path).read())
# Every member that takes the workspace version, in Cargo.lock.
members = re.search(r'^members\s*=\s*\[(.*?)\]', cargo, re.M | re.S)
for member in re.findall(r'"([^"]+)"', members.group(1)) if members else []:
    manifest = open(f"{member}/Cargo.toml").read()
    if not re.search(r'^version(\.workspace\s*=\s*true|\s*=\s*\{\s*workspace\s*=\s*true\s*\})', manifest, re.M):
        continue
    crate = first(r'^name\s*=\s*"([^"]+)"', manifest)
    pattern = r'^name = "%s"\nversion = "([^"]+)"' % re.escape(crate)
    versions[f"Cargo.lock {crate}"] = first(pattern, lock)
if members is None:
    versions["Cargo.toml [workspace] members"] = None

args = sys.argv[1:]
values = set(versions.values())
if None in values or len(values) != 1:
    print("versions differ:", file=sys.stderr)
    for k, v in versions.items():
        print(f"  {k}: {v}", file=sys.stderr)
    sys.exit(1)
version = values.pop()
if not re.fullmatch(r'\d+\.\d+\.\d+(-[0-9A-Za-z.]+)?', version):
    sys.exit(f"{version!r} is not a release version (X.Y.Z or X.Y.Z-pre)")

# Launcher pin consistency across scripts/ensure-clax.sh and all six plugin
# copies: PINNED_VERSION must be empty (unpinned release branch / prod) or equal
# to the checkout's version; SHA256_* must all be empty when unpinned and all
# 64 lowercase hex digits when pinned.
sha_vars = (
    "SHA256_AARCH64_APPLE_DARWIN",
    "SHA256_X86_64_APPLE_DARWIN",
    "SHA256_X86_64_UNKNOWN_LINUX_MUSL",
    "SHA256_AARCH64_UNKNOWN_LINUX_MUSL",
)
pin_errors = []
for path in ("scripts/ensure-clax.sh", "plugins/claude-code/scripts/ensure-clax.sh", "plugins/clax/scripts/ensure-clax.sh", "plugins/clax-grok/scripts/ensure-clax.sh", "plugins/clax-antigravity/scripts/ensure-clax.sh", "plugins/pi/scripts/ensure-clax.sh", "plugins/opencode/scripts/ensure-clax.sh"):
    text = open(path).read()
    pin = first(r'^PINNED_VERSION="([^"]*)"$', text)
    if pin is None:
        pin_errors.append(f"{path}: missing PINNED_VERSION")
        continue
    if pin != "" and pin != version:
        pin_errors.append(f"{path}: PINNED_VERSION is {pin!r}, expected '' or {version!r}")
    for var in sha_vars:
        val = first(rf'^{var}="([^"]*)"$', text)
        if val is None:
            pin_errors.append(f"{path}: missing {var}")
        elif pin == "":
            if val != "":
                pin_errors.append(f"{path}: {var} is non-empty ({val!r}) while PINNED_VERSION is empty")
        elif not re.fullmatch(r'[0-9a-f]{64}', val):
            pin_errors.append(f"{path}: {var} is not a 64-hex SHA256 ({val!r}) while PINNED_VERSION is {pin!r}")
if pin_errors:
    print("launcher pin errors:", file=sys.stderr)
    for e in pin_errors:
        print(f"  {e}", file=sys.stderr)
    sys.exit(1)

if args == ["--print"]:
    print(version)
elif len(args) == 1:
    if args[0] != f"v{version}":
        sys.exit(f"the tag {args[0]} does not match the version {version} (expected v{version})")
elif args:
    sys.exit("usage: check-version.sh [vX.Y.Z | --print]")
PY
