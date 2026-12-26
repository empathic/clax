#!/usr/bin/env bash
# A release's changelog, from the notes people wrote and the commits it
# holds: the text of the release pull request (scripts/release.sh) and of
# the GitHub release (Deploy prod's `tag` job). It reads the git repository
# in the current directory. Tests: scripts/test-release-changelog.sh.
#
#   release-changelog.sh notes <previous release's ref, or ""> <ref>
#
#     Markdown on standard output. Sections, each left out when empty:
#
#       ## Notes            the lines docs/release-notes.md gained in the
#                           range, its headings left out
#       ## Needs attention  the store's migrations, the deploy
#                           configuration and workflows, and the web
#                           lockfile, where the range changed them, by
#                           file. Not the files every release rewrites:
#                           Cargo.lock (the workspace crates' versions)
#                           and the Kubernetes overlay's image tag
#       ## Features         feat commits
#       ## Fixes            fix commits
#       ## Performance      perf commits
#       ## Dependencies     build(deps) commits
#       ## Internal         every other commit
#
#     then `Commits: <n>`, the number listed. Left out of the lists and the
#     count: merge commits (what they merged is listed) and a release's own
#     bookkeeping, "Release X.Y.Z" and "chore(release): ...". With "" for
#     the previous ref the range is all of <ref>'s history.
#
#     Notes are taken by what the file gained since the previous release,
#     not from under a heading, so a note goes out with one release only,
#     whichever heading it was written under.
#
#   release-changelog.sh previous <version> <ref>
#
#     Prints the newest vX.Y.Z tag reachable from <ref> other than
#     v<version>, or nothing when there is none: the ref `notes` takes as
#     the previous release's. The tags must be fetched.
set -euo pipefail

NOTES_FILE=docs/release-notes.md
# git's empty tree: what "" for the previous ref is compared against.
EMPTY_TREE=4b825dc642cb6eb9a060e54bf8d69288fbee4904
# A release's own commits: the cut's (scripts/release.sh) and the carry of
# it to main (scripts/carry-release.sh).
BOOKKEEPING='^(Release [0-9]+\.[0-9]+\.[0-9]+$|chore\(release\): )'

die() {
    echo "release-changelog: $1" >&2
    exit 1
}

# range <prev> <ref>: sets LOG_RANGE and DIFF_FROM.
range() {
    local prev="$1" ref="$2"
    git rev-parse --verify --quiet "${ref}^{commit}" >/dev/null || die "$ref names no commit"
    if [ -n "$prev" ]; then
        git rev-parse --verify --quiet "${prev}^{commit}" >/dev/null || die "$prev names no commit"
        LOG_RANGE="$prev..$ref"
        DIFF_FROM="$prev"
    else
        LOG_RANGE="$ref"
        DIFF_FROM="$EMPTY_TREE"
    fi
}

# added_notes <ref>: the note lines the file gained, without its headings
# and without blank lines at either end.
added_notes() {
    git diff --unified=0 "$DIFF_FROM" "$1" -- "$NOTES_FILE" \
        | sed -n -e '/^+++/d' -e 's/^+//p' \
        | awk '/^#/ { next }
               NF { seen = 1 }
               seen { lines[++n] = $0; if (NF) last = n }
               END { for (i = 1; i <= last; i++) print lines[i] }'
}

# changed <ref> <pathspec...>: the files of those paths the range changed,
# as "a, b".
changed() {
    local ref="$1"
    shift
    git diff --name-only "$DIFF_FROM" "$ref" -- "$@" | paste -sd, - | sed 's/,/, /g'
}

# subjects: every listed commit of the range, as "<sha><tab><subject>".
subjects() {
    local sha subject
    while IFS=$'\t' read -r sha subject; do
        [[ "$subject" =~ $BOOKKEEPING ]] || printf '%s\t%s\n' "$sha" "$subject"
    done < <(git log --no-merges --format='%h%x09%s' --abbrev=7 "$LOG_RANGE")
}

# commits <pattern for the subject> <invert: 0|1>: the commits whose
# subject matches (or, inverted, does not), one list item each.
commits() {
    local pattern="$1" invert="$2" sha subject
    while IFS=$'\t' read -r sha subject; do
        if [[ "$subject" =~ $pattern ]]; then
            ((invert)) || printf -- '- %s (%s)\n' "$subject" "$sha"
        else
            ((!invert)) || printf -- '- %s (%s)\n' "$subject" "$sha"
        fi
    done < <(subjects)
}

section() {
    [ -n "$2" ] || return 0
    printf '## %s\n\n%s\n\n' "$1" "$2"
}

notes() {
    [ $# = 2 ] || die 'usage: release-changelog.sh notes <previous ref or ""> <ref>'
    local prev="$1" ref="$2" attention="" files
    range "$prev" "$ref"
    files="$(changed "$ref" crates/clax-store/src/migrations.rs)"
    [ -z "$files" ] || attention+="- Migrations: $files"$'\n'
    files="$(changed "$ref" '.github/workflows/*.yml' crates/clax-worker/wrangler.jsonc deploy \
        ':(exclude)deploy/k8s/sqlite/kustomization.yaml')"
    [ -z "$files" ] || attention+="- Deploy and workflows: $files"$'\n'
    files="$(changed "$ref" web/pnpm-lock.yaml)"
    [ -z "$files" ] || attention+="- Dependencies: $files"$'\n'

    local feat='^feat(\([^)]*\))?!?: ' fix='^fix(\([^)]*\))?!?: '
    local perf='^perf(\([^)]*\))?!?: ' deps='^build\(deps[^)]*\)!?: '
    section Notes "$(added_notes "$ref")"
    section "Needs attention" "${attention%$'\n'}"
    section Features "$(commits "$feat" 0)"
    section Fixes "$(commits "$fix" 0)"
    section Performance "$(commits "$perf" 0)"
    section Dependencies "$(commits "$deps" 0)"
    section Internal "$(commits "$feat|$fix|$perf|$deps" 1)"
    echo "Commits: $(subjects | wc -l | tr -d ' ')"
}

previous() {
    [ $# = 2 ] || die "usage: release-changelog.sh previous <version> <ref>"
    git rev-parse --verify --quiet "$2^{commit}" >/dev/null || die "$2 names no commit"
    git describe --tags --abbrev=0 --match 'v[0-9]*.[0-9]*.[0-9]*' --exclude "v$1" "$2" 2>/dev/null || true
}

case "${1:-}" in
    notes) shift; notes "$@" ;;
    previous) shift; previous "$@" ;;
    *) die "usage: release-changelog.sh notes|previous ..." ;;
esac
