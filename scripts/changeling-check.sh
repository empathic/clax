#!/usr/bin/env bash
# The changeling check: changeling's own complexity and risk tool
# (ci/changeling, pinned and built by nix) over a pull request's change,
# with changeling's bands and flags unchanged, and two gates on its JSON:
#
#   1. the pull request's think (the badge's figure: every hunk's
#      patch_complexity summed, banded on changeling's PR_BANDS 10/40/120)
#      is not "Very high";
#   2. a Security or DeletedTests flag stands only with a qual: the pull
#      request's commits, its body or its quality/<name> branch name
#      `quality:<name>` for a name some .qual at HEAD has as its subject,
#      or the flagged file is itself a .qual subject.
#
#   scripts/changeling-check.sh BASE HEAD
#
# Env: CHANGELING (the tool, default `changeling` on PATH); PR_BODY_FILE
# (the pull request's body, optional); GITHUB_HEAD_REF (its branch,
# optional); GITHUB_STEP_SUMMARY (where the summary also goes, optional);
# CHANGELING_JSON (where to keep the JSON, default changeling.json).
# Exit 1 when a gate fails, 2 on a usage or tool error.

set -euo pipefail

if [ "$#" -ne 2 ]; then
    echo "usage: $0 BASE HEAD" >&2
    exit 2
fi
base="$1"
head="$2"
tool="${CHANGELING:-changeling}"
json="${CHANGELING_JSON:-changeling.json}"

"$tool" complexity --top 5 "$base" "$head" > changeling.txt || exit 2
"$tool" complexity --top 5 --json "$base" "$head" > "$json" || exit 2
cat changeling.txt
if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
    { echo '```text'; cat changeling.txt; echo '```'; } >> "$GITHUB_STEP_SUMMARY"
fi

failed=0

# 1. The pull request's think, on changeling's pull request scale.
band="$(jq -r '.pr.thinkBand' "$json")"
think="$(jq -r '.pr.think' "$json")"
if [ "$band" = "Very high" ]; then
    echo "changeling-check: the pull request's think is $think, Very high (PR bands $(jq -r '.bands.pr | map(tostring) | join("/")' "$json")): split it" >&2
    failed=1
fi

# 2. Security and DeletedTests flags, each with a qual.
flagged="$(jq -r '(.flags.security // [] | map("security\t" + .path)) + (.flags.deletedTests // [] | map("deletedTests\t" + .path)) | unique | .[]' "$json")"
if [ -n "$flagged" ]; then
    subjects="$(git grep -h -e '' "$head" -- '.qual' '*/.qual' 2>/dev/null \
        | jq -R -r 'fromjson? | .subject // empty' | sort -u || true)"
    named="$(
        {
            git log --format=%B "$base..$head"
            if [ -n "${PR_BODY_FILE:-}" ] && [ -f "$PR_BODY_FILE" ]; then cat "$PR_BODY_FILE"; fi
            case "${GITHUB_HEAD_REF:-}" in
                quality/*) echo "quality:${GITHUB_HEAD_REF#quality/}" ;;
            esac
        } | grep -oE 'quality:[A-Za-z0-9._/-]+' | sed 's/^quality://' | sort -u || true
    )"
    qualified="$(comm -12 <(printf '%s\n' "$named") <(printf '%s\n' "$subjects") | sed -n 1p)"
    while IFS="$(printf '\t')" read -r flag path; do
        if [ -n "$qualified" ]; then
            echo "changeling-check: $flag on $path stands with quality:$qualified"
        elif printf '%s\n' "$subjects" | grep -xF "$path" >/dev/null; then
            echo "changeling-check: $flag on $path stands with its .qual"
        else
            echo "changeling-check: $flag on $path has no qual: name quality:<name> (a .qual subject) in a commit or the pull request body" >&2
            failed=1
        fi
    done <<< "$flagged"
fi

exit "$failed"
