#!/usr/bin/env bash
# Tests scripts/check-release-current.sh in a scratch repository: main
# with releases carried to it (CLAX_VERSION and PINNED_VERSION in
# scripts/ensure-clax.sh, the carry one commit on main), release branches
# cut from it, and tags made before and after a cut. A release branch that
# holds the newest release's pin and carry passes; one cut before that
# release's tag or carry fails, naming why and what to do. git reads no
# global or system config.
set -uo pipefail
HERE="$(cd "$(dirname "$0")/.." && pwd)"
T="$(cd "$(mktemp -d)" && pwd -P)"
trap 'rm -rf "$T"' EXIT
FAILED=0
pass() { echo "PASS: $1"; }
fail() { echo "FAIL: $1"; FAILED=1; }
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
unset GITHUB_HEAD_REF

R="$T/repo"
git init -q -b main "$R"
git -C "$R" config user.name "Release Test"
git -C "$R" config user.email release-test@example.com
git -C "$R" config commit.gpgsign false
git -C "$R" config tag.gpgsign false
mkdir -p "$R/scripts"
cp "$HERE/scripts/check-release-current.sh" "$R/scripts/"

# at VERSION PIN: scripts/ensure-clax.sh at VERSION, pinned to PIN.
at() { printf 'CLAX_VERSION="%s"\nPINNED_VERSION="%s"\n' "$1" "$2" > "$R/scripts/ensure-clax.sh"; }
commit() { git -C "$R" add -A && git -C "$R" commit -q -m "$1"; }
# cut BRANCH FROM VERSION: a release branch from FROM, bumped to VERSION
# (the pin kept).
cut() {
    git -C "$R" switch -q -c "$1" "$2"
    sed -i.bak "s/^CLAX_VERSION=.*/CLAX_VERSION=\"$3\"/" "$R/scripts/ensure-clax.sh"
    rm "$R/scripts/ensure-clax.sh.bak"
    commit "Release $3"
}
# expect NAME WANT_RC PATTERN [ARGS...]: the check on the checked-out
# branch exits WANT_RC with output matching every line of PATTERN
# (fixed strings).
expect() {
    local name="$1" want="$2" pattern="$3" out rc p ok=1
    shift 3
    out="$(cd "$R" && bash scripts/check-release-current.sh "$@" 2>&1)"; rc=$?
    while IFS= read -r p; do
        [ -n "$p" ] || continue
        grep -qF -- "$p" <<< "$out" || ok=0
    done <<< "$pattern"
    if [ "$rc" = "$want" ] && [ "$ok" = 1 ]; then pass "$name"; else fail "$name (rc=$rc: $out)"; fi
}

# No release yet.
at 0.4.0 ""
commit "Clax 0.4.0"
expect "with no tag and no pin, it passes" 0 "no release older than 0.4.0 is tagged, and none is pinned" main
at 0.4.0 0.3.0
commit "Pin by mistake"
expect "a pin with no tag fails" 1 "the plugins pin 0.3.0, but no release older than 0.4.0 is tagged" main
at 0.4.0 ""
commit "Unpin"
git -C "$R" tag v0.4.0
# main gets 0.4.0's carry; 0.5.0 is cut from it.
at 0.4.0 0.4.0
commit "chore(release): 0.4.0, with the plugins pinned to it"
C4="$(git -C "$R" rev-parse HEAD)"
git -C "$R" commit -q --allow-empty -m "Main work"
cut release/0.5.0 main 0.5.0
expect "a release branch with the newest release's pin and carry passes" 0 "0.5.0 holds v0.4.0 and its carry to main (${C4:0:12})" main
expect "with no argument, origin/main is the main ref" 1 "origin/main is not in this repository (fetch it first)"
# 0.5.0 is tagged before its carry; 0.5.1 is cut from main meanwhile.
git -C "$R" tag v0.5.0
git -C "$R" switch -q main
cut release/0.5.1 main 0.5.1
expect "a branch cut after a tag but before its carry fails on the pin and the missing carry" 1 "the plugins pin '0.4.0', but v0.5.0 is the newest release before 0.5.1
main has no commit that pins 0.5.0: the carry of 0.5.0 (Deploy prod's carry job, the pull request carry/0.5.0 into main) has not reached main" main
# The carry lands on main; the branch is still the one cut before it.
git -C "$R" switch -q main
at 0.5.0 0.5.0
commit "chore(release): 0.5.0, with the plugins pinned to it"
C5="$(git -C "$R" rev-parse HEAD)"
git -C "$R" switch -q release/0.5.1
GITHUB_HEAD_REF=release/0.5.1 expect "the same branch once the carry is on main fails, naming the carry it lacks and how to cut again" 1 "the plugins pin '0.4.0', but v0.5.0 is the newest release before 0.5.1: release/0.5.1 was cut before 0.5.0's carry put its pin on main
release/0.5.1 lacks main's carry of 0.5.0, ${C5:0:12} (\"chore(release): 0.5.0, with the plugins pinned to it\")
close its pull request, delete release/0.5.1 (git push origin --delete release/0.5.1) and cut 0.5.1 again from today's main (just release 0.5.1 --i-know-what-i-am-doing)" main
# Pinned by hand on the branch, without main's carry.
at 0.5.1 0.5.0
commit "Pin by hand"
expect "a branch pinned by hand without main's carry fails on the carry alone" 1 "lacks main's carry of 0.5.0" main
if (cd "$R" && bash scripts/check-release-current.sh main 2>&1) | grep -F "the plugins pin" >/dev/null; then
    fail "a branch pinned by hand does not fail on the pin"
else pass "a branch pinned by hand does not fail on the pin"; fi
# Cut again from main after the carry.
cut release/0.5.1-again main 0.5.1
expect "a branch cut after the carry passes" 0 "0.5.1 holds v0.5.0 and its carry to main (${C5:0:12})" main
# Deploy prod tags the release itself: still current (a run again).
git -C "$R" tag v0.5.1
expect "its own version's tag does not count" 0 "0.5.1 holds v0.5.0" main
# A newer release tagged meanwhile.
git -C "$R" tag v0.6.0 main
expect "a newer release's tag fails" 1 "v0.6.0 is tagged, newer than this release's 0.5.1" main
git -C "$R" tag -d v0.6.0 >/dev/null

# A shallow clone, a missing ref, too many arguments.
git clone -q --depth 1 --branch release/0.5.1-again "file://$R" "$T/shallow" 2>/dev/null
if out="$(cd "$T/shallow" && bash scripts/check-release-current.sh origin/main 2>&1)"; then fail "a shallow clone is refused ($out)"
elif grep -qF "a shallow clone cannot be judged" <<< "$out"; then pass "a shallow clone is refused"
else fail "a shallow clone is refused ($out)"; fi
expect "a main ref not in the repository fails" 1 "no-such-ref is not in this repository" no-such-ref
(cd "$R" && bash scripts/check-release-current.sh a b >/dev/null 2>&1); rc=$?
if [ "$rc" = 2 ]; then pass "two arguments are a usage error"; else fail "two arguments are a usage error (rc=$rc)"; fi

exit "$FAILED"
