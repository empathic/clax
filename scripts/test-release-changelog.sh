#!/usr/bin/env bash
# Tests scripts/release-changelog.sh in a scratch git repository: a release
# tagged v0.5.0, then main's commits of each kind, a merge, the carry of a
# release and the next release's own commit.
set -uo pipefail
HERE="$(cd "$(dirname "$0")/.." && pwd)"
T="$(cd "$(mktemp -d)" && pwd -P)"
trap 'rm -rf "$T"' EXIT
FAILED=0
pass() { echo "PASS: $1"; }
fail() { echo "FAIL: $1"; FAILED=1; }

export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null
export GIT_AUTHOR_NAME=T GIT_AUTHOR_EMAIL=t@example.com GIT_COMMITTER_NAME=T GIT_COMMITTER_EMAIL=t@example.com
R="$T/repo"
git init -q -b main "$R"
cd "$R" || exit 1
changelog() { bash "$HERE/scripts/release-changelog.sh" "$@"; }
# commit <subject> [<file> <line to append>]...
commit() {
    local subject="$1"
    shift
    while [ $# -ge 2 ]; do
        mkdir -p "$(dirname "$1")"
        printf '%s\n' "$2" >> "$1"
        git add "$1"
        shift 2
    done
    git commit -q --allow-empty -m "$subject"
}
# sha <subject>: the 7-character ID of the commit with that subject.
sha() { git log --all --format='%h%x09%s' --abbrev=7 | awk -F '\t' -v s="$1" '$2 == s { print $1 }'; }

commit "Clax 0.5.0" docs/release-notes.md "# Release notes" docs/release-notes.md "" \
    docs/release-notes.md "## 0.5.0" docs/release-notes.md "" docs/release-notes.md "- An old note." \
    Cargo.lock "v5" deploy/k8s/sqlite/kustomization.yaml "newTag: 0.5.0"
git tag v0.5.0

# The range's commits.
commit "feat(net): fetch http URLs (#3)" docs/release-notes.md "" docs/release-notes.md "## 0.6.0" \
    docs/release-notes.md "" docs/release-notes.md "- **net.fetch takes http URLs.** And more," \
    docs/release-notes.md "  on a second line."
commit "fix(store)!: a write names its author" crates/clax-store/src/migrations.rs "ALTER TABLE t;"
commit "perf: a faster gallery"
commit "build(deps): bump tokio" web/pnpm-lock.yaml "tokio"
commit "docs: say more" .github/workflows/ci.yml "jobs:" .github/workflows/.qual "{}"
commit "chore(release): 0.5.0, with the plugins pinned to it"
git checkout -q -b side
commit "feat: on a branch"
git checkout -q main
git merge -q --no-ff -m "Merge side" side
commit "Release 0.6.0" Cargo.lock "v6" deploy/k8s/sqlite/kustomization.yaml "newTag: 0.6.0"

want="## Notes

- **net.fetch takes http URLs.** And more,
  on a second line.

## Needs attention

- Migrations: crates/clax-store/src/migrations.rs
- Deploy and workflows: .github/workflows/ci.yml
- Dependencies: web/pnpm-lock.yaml

## Features

- feat: on a branch ($(sha "feat: on a branch"))
- feat(net): fetch http URLs (#3) ($(sha "feat(net): fetch http URLs (#3)"))

## Fixes

- fix(store)!: a write names its author ($(sha "fix(store)!: a write names its author"))

## Performance

- perf: a faster gallery ($(sha "perf: a faster gallery"))

## Dependencies

- build(deps): bump tokio ($(sha "build(deps): bump tokio"))

## Internal

- docs: say more ($(sha "docs: say more"))

Commits: 6"
got="$(changelog notes v0.5.0 HEAD 2>&1)"
if [ "$got" = "$want" ]; then
    pass "notes: the notes the file gained, what needs attention, then the commits by kind, without merges, the release's own commits or the files every release rewrites"
else fail "notes v0.5.0 HEAD ($(diff <(echo "$want") <(echo "$got")))"; fi

got="$(changelog notes HEAD HEAD 2>&1)"
if [ "$got" = "Commits: 0" ]; then pass "notes: an empty range is only its count"
else fail "notes HEAD HEAD ($got)"; fi

got="$(changelog notes "" v0.5.0 2>&1)"
want="## Notes

- An old note.

## Internal

- Clax 0.5.0 ($(sha "Clax 0.5.0"))

Commits: 1"
if [ "$got" = "$want" ]; then pass "notes: with no previous release, all of the history"
else fail "notes \"\" v0.5.0 ($got)"; fi

got="$(changelog notes v0.4.0 HEAD 2>&1)"
if [ $? = 1 ] && [ "$got" = "release-changelog: v0.4.0 names no commit" ]; then pass "notes: a previous ref that is no commit is refused"
else fail "notes v0.4.0 HEAD ($got)"; fi

# previous: the newest release tag the ref holds, other than the version's own.
git tag v0.6.0
git tag vnext
if [ "$(changelog previous 0.6.0 HEAD)" = v0.5.0 ] && [ "$(changelog previous 0.7.0 HEAD)" = v0.6.0 ] \
    && [ "$(changelog previous 0.5.0 v0.5.0)" = "" ]; then
    pass "previous: the newest vX.Y.Z tag reachable, never the version's own, nothing before the first"
else fail "previous ($(changelog previous 0.6.0 HEAD) $(changelog previous 0.7.0 HEAD) $(changelog previous 0.5.0 v0.5.0))"; fi

got="$(changelog 2>&1)"
if [ $? = 1 ] && [ "$got" = "release-changelog: usage: release-changelog.sh notes|previous ..." ]; then pass "no command: the usage"
else fail "no command ($got)"; fi

exit "$FAILED"
