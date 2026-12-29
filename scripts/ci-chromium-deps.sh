#!/usr/bin/env bash
# Chromium's system libraries for the browser tests on a CI runner, as
# `playwright install-deps chromium` installs them, without its
# `apt-get update` when the runner's package lists already have them.
#
#   scripts/ci-chromium-deps.sh
#
# The locked Playwright (//web:playwright) says what is missing
# (`install-deps --dry-run`, which runs `apt-get install -s` on its list):
#   - nothing: done;
#   - some packages: they are installed from the runner's own package
#     lists, and when that fails (lists missing, or a mirror that no longer
#     has their versions), after `apt-get update`;
#   - an answer this script does not read: the full `install-deps`.
# Every path ends with the packages Playwright names installed, or fails.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.." || exit 1

playwright=(bazelisk run //web:playwright --)
full() {
    echo "$1: the full install-deps"
    exec "${playwright[@]}" install-deps chromium
}

# Exit 1 with a list when packages are missing: not a failure here.
status=0
plan="$("${playwright[@]}" install-deps --dry-run chromium)" || status=$?
if grep -qx 'All system dependencies are installed.' <<< "$plan"; then
    echo "Chromium's system libraries: all installed"
    exit 0
fi
[ "$status" -le 1 ] || full "install-deps --dry-run failed ($status)"
grep -q '^Missing system dependencies ([0-9]*):$' <<< "$plan" ||
    full "install-deps --dry-run said neither 'installed' nor 'missing'"

missing=()
while IFS= read -r name; do
    missing+=("$name")
done < <(sed -n 's/^  \([a-z0-9][a-z0-9+.-]*\)$/\1/p' <<< "$plan")
[ "${#missing[@]}" -gt 0 ] || full "no package names in install-deps --dry-run's list"

echo "Chromium's system libraries: installing ${#missing[@]}: ${missing[*]}"
install=(sudo apt-get install -y -q --no-install-recommends "${missing[@]}")
if ! "${install[@]}"; then
    echo "not from the runner's package lists: after apt-get update"
    sudo apt-get update -q
    "${install[@]}"
fi
