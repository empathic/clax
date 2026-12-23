#!/usr/bin/env bash
# Checks that a release's tree holds every release published before it
# (docs/prod.md, "Releasing"): CI's `version` job runs it on each pull
# request into prod, and Deploy prod's candidate job on the merge commit
# before anything ships.
#
#   check-release-current.sh [<main ref>]       default: origin/main
#
# With V this checkout's version (CLAX_VERSION in scripts/ensure-clax.sh)
# and N the newest vX.Y.Z tag older than V, it exits 0 when
#   - no vX.Y.Z tag is newer than V;
#   - the plugins' pin (PINNED_VERSION in scripts/ensure-clax.sh) is N, or
#     nothing when no tag is older than V;
#   - HEAD holds the commit of <main ref>'s first-parent line that pinned
#     N: the carry of N to main (scripts/carry-release.sh), whose version
#     and pin files the release branch must hold, or its own carry
#     conflicts with main in each of them;
# and otherwise 1, naming each failure and what to do on stderr. A tag
# made after a release branch was cut is what fails it: CI's result on the
# pull request is current only for the tags of its run, so Deploy prod's
# recheck job runs this check again on every open release pull request
# once it tags a release.
#
# Reads git alone: the tags and <main ref> must be fetched (a shallow
# clone is refused).
set -uo pipefail
cd "$(dirname "$0")/.." || exit 1
[ $# -le 1 ] || { echo "usage: check-release-current.sh [<main ref>]" >&2; exit 2; }
main="${1:-origin/main}"
FAILED=0
no() { echo "check-release-current: $*" >&2; FAILED=1; }

if [ "$(git rev-parse --is-shallow-repository 2>/dev/null)" = true ]; then
    echo "check-release-current: a shallow clone cannot be judged: fetch the history and tags (actions/checkout with fetch-depth: 0)" >&2
    exit 1
fi
git rev-parse --verify --quiet "$main^{commit}" >/dev/null \
    || { echo "check-release-current: $main is not in this repository (fetch it first)" >&2; exit 1; }
v="$(sed -n 's/^CLAX_VERSION="\(.*\)"$/\1/p' scripts/ensure-clax.sh)"
pin="$(sed -n 's/^PINNED_VERSION="\(.*\)"$/\1/p' scripts/ensure-clax.sh)"
semver() { [[ $1 =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]]; }
semver "$v" || { echo "check-release-current: scripts/ensure-clax.sh names no X.Y.Z CLAX_VERSION" >&2; exit 1; }
# A sort key for X.Y.Z: each part zero-padded.
key() { local a b c; IFS=. read -r a b c <<< "$1"; printf '%09d%09d%09d' "$a" "$b" "$c"; }
vk="$(key "$v")"

newest="" newer=""
for t in $(git tag -l 'v*'); do
    t="${t#v}"
    semver "$t" || continue
    tk="$(key "$t")"
    if [[ $tk > $vk ]]; then
        if [ -z "$newer" ] || [[ $tk > $(key "$newer") ]]; then newer="$t"; fi
    elif [[ $tk < $vk ]]; then
        if [ -z "$newest" ] || [[ $tk > $(key "$newest") ]]; then newest="$t"; fi
    fi
done
branch="the release branch"
if [ -n "${GITHUB_HEAD_REF:-}" ]; then branch="$GITHUB_HEAD_REF"; fi
again="close its pull request, delete $branch (git push origin --delete $branch) and cut $v again from today's main (just release $v --i-know-what-i-am-doing)"

if [ -n "$newer" ]; then
    no "v$newer is tagged, newer than this release's $v: cut a release newer than $newer instead"
fi
if [ -z "$newest" ]; then
    [ -z "$pin" ] || no "the plugins pin $pin, but no release older than $v is tagged: pin a published release (scripts/pin-release.sh)"
    [ "$FAILED" = 0 ] && echo "no release older than $v is tagged, and none is pinned"
    exit "$FAILED"
fi
if [ "$pin" != "$newest" ]; then
    no "the plugins pin '${pin:-nothing}', but v$newest is the newest release before $v: $branch was cut before $newest's carry put its pin on main; $again"
fi
# The carry of N: the oldest commit of main's first-parent line whose
# change adds N's pin line.
carry="$(git log --first-parent --format=%H -G "^PINNED_VERSION=\"$newest\"\$" "$main" -- scripts/ensure-clax.sh | tail -n 1)"
if [ -z "$carry" ]; then
    no "$main has no commit that pins $newest: the carry of $newest (Deploy prod's carry job, the pull request carry/$newest into main) has not reached main; wait for it, then $again"
elif ! git merge-base --is-ancestor "$carry" HEAD; then
    no "$branch lacks $main's carry of $newest, ${carry:0:12} (\"$(git log -1 --format=%s "$carry")\"): it was cut before that carry reached main, and its own carry would conflict with main; $again"
fi
[ "$FAILED" = 0 ] && echo "$v holds v$newest and its carry to main (${carry:0:12}), and no newer release is tagged"
exit "$FAILED"
