#!/usr/bin/env bash
# Writes a new Clax version into every place scripts/check-version.sh reads
# (the Kubernetes overlays' image tag included), regenerates the plugins'
# files (scripts/sync-plugins.py: the skills' tool blocks name the plugin
# version, and each plugin carries a copy of the wrapper), then runs
# check-version.sh.
# Usage: bump-version.sh X.Y.Z
#
# Cargo.lock names the workspace crates' versions. It is rewritten here,
# offline, for every member whose manifest takes `version.workspace`, so a
# `--locked` build passes without a `cargo update`.
set -euo pipefail
cd "$(dirname "$0")/.."
[ $# = 1 ] || { echo "usage: bump-version.sh X.Y.Z" >&2; exit 2; }
python3 - "$1" <<'PY'
import re, sys, pathlib
new = sys.argv[1]
if not re.fullmatch(r'\d+\.\d+\.\d+(-[0-9A-Za-z.]+)?', new):
    sys.exit(f"{new!r} is not a release version (X.Y.Z or X.Y.Z-pre)")

# Every substitution is made in memory first; files are written only once all
# of them have matched, so a pattern that fails to match changes nothing.
pending = {}

# count=None: every match, of which there must be one or more.
def sub(path, pattern, count=1):
    text = pending[path] if path in pending else pathlib.Path(path).read_text()
    out, n = re.subn(pattern, lambda m: m.group(1) + new + m.group(3), text, count=count or 0, flags=re.M)
    if (n < 1) if count is None else (n != count):
        sys.exit(f"{path}: expected {count} version(s) matching {pattern!r}, found {n}; no file was changed")
    pending[path] = out

def workspace_versioned():
    """The workspace members whose manifest takes the workspace version."""
    cargo = pathlib.Path("Cargo.toml").read_text()
    block = re.search(r'^members\s*=\s*\[(.*?)\]', cargo, re.M | re.S)
    if not block:
        sys.exit("Cargo.toml: no [workspace] members; no file was changed")
    names = []
    for member in re.findall(r'"([^"]+)"', block.group(1)):
        manifest = pathlib.Path(member, "Cargo.toml").read_text()
        if re.search(r'^version(\.workspace\s*=\s*true|\s*=\s*\{\s*workspace\s*=\s*true\s*\})', manifest, re.M):
            names.append(re.search(r'^name\s*=\s*"([^"]+)"', manifest, re.M).group(1))
    return names

sub("Cargo.toml", r'(\[workspace\.package\]\s*\nversion\s*=\s*")([^"]+)(")')
crates = workspace_versioned()
for crate in crates:
    sub("Cargo.lock", r'(^name = "%s"\nversion = ")([^"]+)(")' % re.escape(crate))
for f in ("plugins/claude-code/.claude-plugin/plugin.json", "plugins/clax/.codex-plugin/plugin.json", "plugins/clax-grok/.grok-plugin/plugin.json", "plugins/clax-antigravity/.antigravity-plugin/plugin.json", "plugins/pi/package.json", "plugins/opencode/package.json"):
    sub(f, r'(^  "version": ")([^"]+)(")')
sub(".claude-plugin/marketplace.json", r'("version": ")([^"]+)(")', count=2)
sub("scripts/ensure-clax.sh", r'(^CLAX_VERSION=")([^"]+)(")')
# Clear PINNED_VERSION and SHA256_* whenever bumping to a version different from
# the current pin so a release branch/binary never carries the previous release's
# pin or checksums.
ensure_text = pending["scripts/ensure-clax.sh"]
cur_pin = re.search(r'^PINNED_VERSION="([^"]*)"$', ensure_text, re.M)
if cur_pin is None:
    sys.exit('scripts/ensure-clax.sh: expected 1 PINNED_VERSION="..." line, found 0; no file was changed')
if cur_pin.group(1) != new:
    for var in (
        "PINNED_VERSION",
        "SHA256_AARCH64_APPLE_DARWIN",
        "SHA256_X86_64_APPLE_DARWIN",
        "SHA256_X86_64_UNKNOWN_LINUX_MUSL",
        "SHA256_AARCH64_UNKNOWN_LINUX_MUSL",
    ):
        ensure_text, n = re.subn(rf'(^{var}=")([^"]*)(")$', r'\g<1>\g<3>', ensure_text, count=1, flags=re.M)
        if n != 1:
            sys.exit(f'scripts/ensure-clax.sh: expected 1 {var}="..." line, found {n}; no file was changed')
    pending["scripts/ensure-clax.sh"] = ensure_text
# The clax-fleet image the Kubernetes overlay runs, which the release tag's
# fleet-image workflow publishes, and the docs' examples of it.
sub("deploy/k8s/sqlite/kustomization.yaml", r'(^    newTag: ")([^"]+)(")')
sub("docs/kubernetes.md", r'(/releases/download/v)([0-9][0-9A-Za-z.-]*)(/clax-fleet\.yaml)')
sub("docs/kubernetes.md", r'(ghcr\.io/empathic/clax-fleet:)([0-9][0-9A-Za-z.-]*)()', count=None)
for path, text in pending.items():
    pathlib.Path(path).write_text(text)
PY
python3 scripts/sync-plugins.py
scripts/check-version.sh "v$1"
echo "bumped to $1"
