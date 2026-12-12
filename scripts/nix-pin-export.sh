#!/usr/bin/env bash
# Build the flake packages bdelanghe/home pins for one system, at this checkout's commit, and export their
# closures as an unsigned file store, with manifest.json naming the rev and each out path. Run by
# .github/workflows/nix-pin-darwin.yml; home's pins/empathic/pin.sh downloads the result, holds each path to
# the out path its own evaluation gives, and only then signs it into the tailnet cache. Nothing here signs.
#
# usage: scripts/nix-pin-export.sh <system> <rev> <out-dir> [package...]   (default: clax claude-plugin)
set -euo pipefail
system=${1:?usage: nix-pin-export.sh <system> <rev> <out-dir> [package...]}
rev=${2:?usage: nix-pin-export.sh <system> <rev> <out-dir> [package...]}
out=${3:?usage: nix-pin-export.sh <system> <rev> <out-dir> [package...]}
shift 3
pkgs=("$@")
[ "${#pkgs[@]}" -gt 0 ] || pkgs=(clax claude-plugin)
[[ "$rev" =~ ^[0-9a-f]{40}$ ]] || { echo "rev must be 40 hex digits: $rev" >&2; exit 2; }
head=$(git rev-parse HEAD)
[ "$head" = "$rev" ] || { echo "the checkout is at $head, not $rev" >&2; exit 2; }
[ -z "$(git status --porcelain)" ] || { echo "the checkout has changes: refusing to build a pin from it" >&2; exit 2; }

rm -rf "$out"
mkdir -p "$out"
built='{}'
paths=()
for p in "${pkgs[@]}"; do
  o=$(nix build --no-link --print-out-paths ".#packages.$system.$p")
  nar=$(nix path-info --json "$o" | jq -r 'if type == "array" then .[0].narHash else .[].narHash end')
  echo "$p $o $nar" | tee -a "${GITHUB_STEP_SUMMARY:-/dev/null}"
  built=$(jq -c --arg p "$p" --arg o "$o" --arg n "$nar" '. + {($p): {path: $o, narHash: $n}}' <<<"$built")
  paths+=("$o")
done
nix copy --to "file://$out/store?compression=zstd" "${paths[@]}"
jq -n --arg rev "$rev" --arg s "$system" --argjson b "$built" '{rev: $rev, system: $s, packages: $b}' > "$out/manifest.json"
echo "exported ${#paths[@]} closures for $system at $rev to $out"
