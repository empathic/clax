#!/usr/bin/env bash
# Cuts a Clax release: the pull request from release/X.Y.Z into prod, the
# one local step of a release (docs/usage.md, "Releasing"). The pull
# request is staging; merging it releases it, in GitHub Actions (Deploy
# prod: the deploy, once the owner approves, the GitHub release, the carry
# to main with the plugins' pin, the Pi package).
#
#   scripts/release.sh                                    the current release and the next ones
#   scripts/release.sh X.Y.Z                              a dry run
#   scripts/release.sh X.Y.Z --i-know-what-i-am-doing     cuts the pull request
#   ... --verbose                                         streams every step's output
#
# With no version it prints the current release (origin's newest vX.Y.Z
# tag, or origin/prod's version when that is newer), the versions origin's
# prod and main are at (and main's pin), any release pull request open
# into prod, what is unfinished of the release before (see "The release
# before" below), the workflow runs waiting on the owner's approval (see
# waiting below; a dry run ends with them too), and the next patch, minor
# and major versions, as the commands that cut them; it changes nothing (it
# fetches origin's main and prod).
#
# The dry run, the default, runs the read-only checks and prints every step
# with whether it is done already; it changes nothing (it fetches origin's
# main and prod, and the release branch when origin has it, which moves only
# the remote-tracking refs). With --i-know-what-i-am-doing it acts, as the
# checkout's git identity, signing with its signing key. It builds and
# tests nothing: CI does, on the pull request.
#
# The steps run in order, each once the one before it is done. Steps 2-8
# work in a worktree of their own, target/release/worktree-X.Y.Z, which
# step 8 removes once the branch is pushed: the checkout the script is run
# from stays on its branch, with its changes, untouched. (When release/X.Y.Z
# is checked out in some worktree already, they work there, and leave it.)
#
#    1  preflight: while there are steps to do, the checkout it is run from
#       is on main, at origin/main's commit; gh signed in; X.Y.Z newer than every v* tag and than
#       origin/prod's version; until the pull request is open, the release
#       before it finished (see "The release before" below); commit
#       signing works; the tools present;
#       release/X.Y.Z, where there is one, ahead of origin/prod only by
#       merges of origin/main and the release commit, and its worktree
#       clean. A failure here changes nothing.
#    2  git worktree add -b release/X.Y.Z target/release/worktree-X.Y.Z
#       origin/prod (or on that branch, when it exists here or on origin)
#    3  a signed merge of origin/main into it, "Merge origin/main into
#       release/X.Y.Z" (none when it has origin/main already); where prod
#       and main changed the same lines, and main is at prod's version (its
#       release was carried), it takes main's, naming the files
#    4  scripts/bump-version.sh X.Y.Z
#    5  just bazel-sync, until it changes nothing (at most 4 runs)
#    6  scripts/check-version.sh: the version files agree
#    7  a signed commit "Release X.Y.Z" (git commit -S -a)
#    8  git push origin release/X.Y.Z; then the worktree and the local
#       branch it made go
#    9  gh pr create --base prod --head release/X.Y.Z, with the release's
#       checklist, then its changelog since origin/prod
#       (scripts/release-changelog.sh notes); the run stops here
#   10  the owner merges the pull request on GitHub, with a merge commit,
#       once CI and staging pass, and approves Deploy prod's deploy.
#
# A run while the pull request is open prints its URL and changes nothing;
# one once origin's prod is at X.Y.Z prints the Deploy prod run that
# releases it. A run that fails stops at that step, says which, and changes
# nothing after it. Run the same command again: each step's state is read
# from git and GitHub (the version files, the commits by subject, the
# release branch here and on origin, its pull request's state), so the run
# resumes at the first step not done. In the release branch's worktree,
# uncommitted changes are taken only while steps 4-6 are pending the
# release commit; any other change, an untracked file, or a commit other
# than the release's own, refuses to run.
# It never force-pushes, and checks that every commit it pushes carries a
# signature.
#
# Before the first step it lists every step, done or to do, with an
# estimate of the time in all and still to run: the steps' durations in
# earlier runs' logs (target/release/*.log), averaged, or else typical
# ones; the pull request's review is not counted. Each step then prints one
# line, with the share of the estimate done ([42%]; steps found done count
# in full), and a step that runs longer prints a heartbeat about every 30
# seconds: the time it has taken, the time left, and what is cheap to tell.
# Everything a step prints goes to target/release/X.Y.Z.log only; a failed
# step's last 50 lines are printed with the log's path. With --verbose the
# steps' output streams to the terminal too, as well as to the log, and
# there is no heartbeat. The pull request's URL always reaches the
# terminal.
#
# The release before: a release is not cut while the one before it is
# still on its way, since what the cut takes from origin/main would then
# lack that release's carry (its version and the plugins' pin), and the
# new release's CI and its own carry would fail once that release is
# tagged. Preflight refuses, saying what to wait for, while
#   - origin/prod holds a version with no vX.Y.Z tag on origin, unless the
#     newest Deploy prod run on origin/prod's tip ended without success:
#     that release failed before it was tagged, and the new one, cut on
#     top of it, carries it to main with its own (scripts/carry-release.sh),
#     and Deploy prod will not tag that release while the new one's pull
#     request is open;
#   - origin's newest vX.Y.Z tag is newer than origin/main's version or
#     its plugins' pin: that release is published, but its carry has not
#     reached main (Deploy prod's carry job; run Deploy prod again when it
#     failed). No release cut before its carry could pass CI.
# There is no flag that skips this. With no version, the listing names the
# same reasons.
#
# It works from any directory: the checkout is the one holding this script.
#
# Environment:
#   GH_REPO                     the GitHub repository (default: origin's)
#   CLAX_RELEASE_HEARTBEAT_SECONDS
#                               seconds between heartbeats (30; 0: none)
#   CLAX_RELEASE_NOW_FILE       a file holding the time, in seconds since
#                               the epoch, read in place of the clock; for
#                               tests
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
ACT_FLAG="--i-know-what-i-am-doing"
# The branch releases come from, and the last step.
PROD=prod
LAST=10

usage() {
    echo "usage: scripts/release.sh [X.Y.Z [$ACT_FLAG] [--verbose]]" >&2
    exit 2
}
V=""
ACT=0
VERBOSE=0
for arg in "$@"; do
    case "$arg" in
        "$ACT_FLAG") ACT=1 ;;
        --verbose) VERBOSE=1 ;;
        -h|--help) sed -n '2,/^set -euo/p' "${BASH_SOURCE[0]}" | sed '$d; s/^# \{0,1\}//'; exit 0 ;;
        -*) usage ;;
        *) [ -z "$V" ] || usage; V="$arg" ;;
    esac
done
[ -n "$V" ] || [ "$ACT$VERBOSE" = 00 ] || usage
TAG="v$V"
RB="release/$V"
REL_SUBJECT="Release $V"
MERGE_SUBJECT="Merge origin/main into $RB"
LOG="$ROOT/target/release/$V.log"
# The worktree steps 2-8 make for the release branch, and how it is shown.
WT_SHOWN="target/release/worktree-$V"
WT_HOME="$ROOT/$WT_SHOWN"
RESUME="scripts/release.sh $V $ACT_FLAG"
# 1 once the run acts: from then on, say and logged append to LOG.
LOGGING=0
# 1 inside a step that is not --verbose: its output goes to LOG already.
IN_LOG=0
HEARTBEAT="${CLAX_RELEASE_HEARTBEAT_SECONDS:-30}"
# The terminal, for what a quiet step shows there (tell, npm publish).
exec 3>&1 4>&2

g() { git -C "$ROOT" "$@"; }
# git in the release branch's worktree, WT.
w() { git -C "$WT" "$@"; }
# What this shares with scripts/release-sdk.sh: versions, signing, the npm
# environment, npm, workflow runs and their waits.
# shellcheck source=scripts/lib/release-common.sh
. "$ROOT/scripts/lib/release-common.sh"
say() {
    printf '%s\n' "$*"
    if [ "$LOGGING" = 1 ] && [ "$IN_LOG" = 0 ]; then printf '%s\n' "$*" >> "$LOG"; fi
}
# Says something on the terminal also from inside a quiet step.
tell() {
    if [ "$IN_LOG" = 1 ]; then printf '%s\n' "$*" >&3; fi
    say "$*"
}
# Runs a command, its output appended to the log, and shown with --verbose.
logged() {
    if [ "$IN_LOG" = 1 ]; then "$@" 2>&1; else "$@" 2>&1 | tee -a "$LOG"; fi
}

# --- progress -------------------------------------------------------------------

now() {
    if [ -n "${CLAX_RELEASE_NOW_FILE:-}" ]; then cat "$CLAX_RELEASE_NOW_FILE"; else date +%s; fi
}
# A duration in seconds as 45s, 3m12s, 1h05m or 8d02h.
dur() {
    local s="$1"
    if [ "$s" -ge 86400 ]; then printf '%dd%02dh' $((s / 86400)) $((s % 86400 / 3600))
    elif [ "$s" -ge 3600 ]; then printf '%dh%02dm' $((s / 3600)) $((s % 3600 / 60))
    elif [ "$s" -ge 60 ]; then printf '%dm%02ds' $((s / 60)) $((s % 60))
    else printf '%ds' "$s"; fi
}
# A duration still to come, rounded: "about 18m", or "under a minute".
about() {
    if [ "$1" -ge 60 ]; then printf 'about %dm' $((($1 + 30) / 60)); else printf 'under a minute'; fi
}
# Each step's expected seconds: typical durations, replaced by the average
# of the durations earlier runs' logs recorded ("== step N of 21 ran Ss";
# logs of the earlier numbering, "== step N ran Ss", are not read).
# bazel-sync (5) resolves the third-party crates again: the bump changes
# every workspace crate's version in Cargo.lock.
WEIGHTS=([1]=10 [2]=5 [3]=5 [4]=5 [5]=600 [6]=5 [7]=5 [8]=10 [9]=5 [10]=5)
LEARNED_FROM=0
learn_weights() {
    local f n s
    local -a logs=()
    for f in "$ROOT"/target/release/*.log; do [ -f "$f" ] && logs+=("$f"); done
    [ "${#logs[@]}" -gt 0 ] || return 0
    while read -r n s; do
        WEIGHTS[n]="$s"
        LEARNED_FROM="${#logs[@]}"
    done < <(awk -v last="$LAST" '$1 == "==" && $2 == "step" && $3 ~ /^[0-9]+$/ && $4 == "of" && $5 == last \
            && $6 == "ran" && $7 ~ /^[0-9]+s$/ { sum[$3] += $7 + 0; c[$3]++ }
        END { for (n in c) { a = int(sum[n] / c[n] + 0.5); print n, (a < 1 ? 1 : a) } }' "${logs[@]}")
}
TOTAL_W=0
total_weight() {
    local n t=0
    for n in $(seq 1 "$LAST"); do t=$((t + WEIGHTS[n])); done
    echo "$t"
}
pct() { echo $(($1 * 100 / TOTAL_W)); }
# The weight of the steps done, and the step under way: STEP, its start
# STEP_START.
DONE_W=0
STEP=1
STEP_START=0
# HB_DIR holds what a step says of itself for the heartbeat: detail (one
# line), run (the workflow run it waits for), pause (no heartbeat now).
HB_DIR=""
TICKER=""
detail() { if [ -n "$HB_DIR" ]; then printf '%s\n' "$*" > "$HB_DIR/detail"; fi; }
# What a heartbeat can tell of the step under way.
step_detail() {
    local d="" id jobs
    if [ -s "$HB_DIR/detail" ]; then d="$(cat "$HB_DIR/detail")"; fi
    if [ -s "$HB_DIR/run" ]; then
        id="$(cat "$HB_DIR/run")"
        jobs="$(gh run view "$id" --json jobs \
            --jq '"\([.jobs[] | select(.status == "completed")] | length)/\(.jobs | length) jobs done"' 2>/dev/null)" || jobs=""
        if [ -n "$jobs" ]; then d="${d:+$d, }$jobs"; fi
    fi
    printf '%s' "$d"
}
# One heartbeat line: "[40%] step 5/10 Sync Bazel with Cargo: run 2,
# 1m12s (about 9m left, estimated)", or, once the step has run longer than
# its weight, "(past this step's estimate of 10m00s; how much longer is not
# known)". The step counts for no more than its weight.
heartbeat() {
    local e cur d left p rest
    e=$(($(now) - STEP_START))
    cur="$e"
    [ "$cur" -le "${WEIGHTS[STEP]}" ] || cur="${WEIGHTS[STEP]}"
    left=$((TOTAL_W - DONE_W - cur))
    p="$(pct $((DONE_W + cur)))"
    [ "$p" -le 99 ] || p=99
    d="$(step_detail)"
    # Past its estimate, a step's end is not known: no time left is claimed.
    if [ "$e" -gt "${WEIGHTS[STEP]}" ]; then
        rest="past this step's estimate of $(dur "${WEIGHTS[STEP]}"); how much longer is not known"
    else
        rest="$(about "$left") left, estimated"
    fi
    printf '[%d%%] step %d/%d %s: %s%s (%s)\n' "$p" "$STEP" "$LAST" "${TITLES[STEP]}" "${d:+$d, }" "$(dur "$e")" "$rest"
}
# Prints a heartbeat to the terminal every HEARTBEAT seconds until stopped.
HB_SLEEP=""
ticker() {
    trap - EXIT
    trap 'if [ -n "$HB_SLEEP" ]; then kill "$HB_SLEEP" 2>/dev/null; fi; exit 0' TERM
    while :; do
        sleep "$HEARTBEAT" &
        HB_SLEEP=$!
        wait "$HB_SLEEP" || true
        HB_SLEEP=""
        [ -e "$HB_DIR/pause" ] || heartbeat >&3 2>/dev/null || true
    done
}
start_ticker() {
    rm -f "$HB_DIR/detail" "$HB_DIR/run" "$HB_DIR/pause"
    if [ "$VERBOSE" = 0 ] && [ "$HEARTBEAT" != 0 ]; then
        ticker &
        TICKER=$!
    fi
}
stop_ticker() {
    if [ -n "$TICKER" ]; then
        kill "$TICKER" 2>/dev/null || true
        wait "$TICKER" 2>/dev/null || true
        TICKER=""
    fi
}
cleanup() {
    stop_ticker
    if [ -n "$HB_DIR" ]; then rm -rf "$HB_DIR"; fi
}
trap cleanup EXIT

# --- state, read from git and GitHub -------------------------------------------

# The worktree that has the release branch checked out, or nothing.
branch_worktree() {
    g worktree list --porcelain | awk -v b="branch refs/heads/$RB" '/^worktree / { p = substr($0, 10) } $0 == b { print p }'
}
# The Clax version commit $1 carries (its scripts/ensure-clax.sh), or nothing.
version_at() { g show "$1:scripts/ensure-clax.sh" 2>/dev/null | sed -n 's/^CLAX_VERSION="\(.*\)"$/\1/p'; }
# The oldest commit in revision range $2 whose subject is exactly $1.
subject_in() {
    g log --format='%H%x09%s' --fixed-strings --grep="$1" "$2" -- 2>/dev/null | awk -F '\t' -v s="$1" '$2 == s { h = $1 } END { print h }'
}
has_ref() { g rev-parse -q --verify "$1^{commit}" >/dev/null 2>&1; }
is_signed_commit() { g cat-file commit "$1" | grep -E '^gpgsig(-sha256)? ' >/dev/null; }
# The newest pull request from the release branch into prod, as "STATE URL"
# (OPEN, CLOSED or MERGED), or nothing.
pr_state() {
    gh pr list --head "$RB" --base "$PROD" --state all --limit 1 --json state,url --jq '.[] | "\(.state) \(.url)"'
}
# The plugins' pin commit $1 carries (its scripts/ensure-clax.sh), or nothing.
pin_at() { g show "$1:scripts/ensure-clax.sh" 2>/dev/null | sed -n 's/^PINNED_VERSION="\(.*\)"$/\1/p'; }
# The newest X.Y.Z of the tags in `git ls-remote --tags` output $1, or nothing.
newest_tag() {
    local t newest=""
    while read -r _ t; do
        t="${t#refs/tags/v}"
        semver_ok "$t" || continue
        if [ -z "$newest" ] || [ "$(ver_cmp "$t" "$newest")" = 1 ]; then newest="$t"; fi
    done <<< "$1"
    printf '%s' "$newest"
}
# The newest Deploy prod run on commit $1 that is not the hourly drift
# check, as "STATUS/CONCLUSION URL" (the conclusion empty until it ends),
# or nothing.
deploy_run() {
    gh run list --workflow deploy-prod.yml --commit "$1" --limit 10 --json event,status,conclusion,url \
        --jq '[.[] | select(.event != "schedule")][0] // empty | "\(.status)/\(.conclusion // "") \(.url)"'
}

# The workflows of the release whose jobs run in an environment that may
# wait on the owner's approval: GitHub shows such a wait only on the run's
# own page, and a run its concurrency group queues behind one shows nothing.
WAIT_WORKFLOWS=(deploy-prod.yml publish-pi.yml staging.yml)
# A run that has waited this long is stale.
STALE_WAIT_SECONDS=86400
# Prints, under a heading, each run of WAIT_WORKFLOWS that waits on an
# environment's approval: what it is for, the environment, how long it has
# waited (since the run last changed, which its wait did), its URL, the runs
# of its workflow queued behind it, and, once it has waited
# STALE_WAIT_SECONDS or a newer release supersedes it, what to do. GitHub's
# repository-wide list does not filter by "waiting"; each workflow's does:
# one call per workflow, then per waiting run its pending deployments and
# its workflow's pending runs. $1 is origin's newest tag's X.Y.Z, or
# nothing.
waiting() {
    local newest="$1" wf runs line id born at sha url name title commit v envs pend behind n waited t
    local -a found=()
    for wf in "${WAIT_WORKFLOWS[@]}"; do
        runs="$(gh run list --workflow "$wf" --status waiting --limit 10 --json databaseId,createdAt,updatedAt,headSha,url,workflowName,displayTitle \
            --jq '.[] | "\(.databaseId)\t\(.createdAt | fromdateiso8601)\t\(.updatedAt | fromdateiso8601)\t\(.headSha)\t\(.url)\t\(.workflowName)\t\(.displayTitle)"' 2>/dev/null)" \
            || { say ""; say "Waiting on you: could not check (gh run list --workflow $wf --status waiting failed; is gh signed in?)"; return 0; }
        while IFS= read -r line; do
            [ -n "$line" ] && found+=("$wf	$line")
        done <<< "$runs"
    done
    say ""
    if [ "${#found[@]}" = 0 ]; then
        say "Waiting on you: nothing (no run of ${WAIT_WORKFLOWS[*]} waits on an approval)"
        return 0
    fi
    say "Waiting on you (GitHub shows these only on each run's page; approve or reject under Review deployments):"
    for line in "${found[@]}"; do
        IFS=$'\t' read -r wf id born at sha url name title <<< "$line"
        # The commit it is for: the one its title names (Publish Pi package
        # names the one it publishes), else the run's head.
        commit="${title##* }"
        [[ "$commit" =~ ^[0-9a-f]{40}$ ]] || commit="$sha"
        v="$(version_at "$commit")" || v=""
        envs="$(gh api "repos/$GH_REPO/actions/runs/$id/pending_deployments" --jq '[.[].environment.name] | join(", ")' 2>/dev/null)" || envs=""
        waited=$(($(now) - at))
        [ "$waited" -ge 0 ] || waited=0
        if [ -n "$v" ]; then t="for $v (commit ${commit:0:12})"; else t="\"$title\""; fi
        if [ -n "$envs" ]; then envs="the $envs environment's approval"; else envs="an approval"; fi
        say "  $name ($wf), $t: waits on $envs, for $(dur "$waited"); $url"
        # Later runs its concurrency group holds back: pending, no job started.
        pend="$(gh run list --workflow "$wf" --status pending --limit 20 --json createdAt \
            --jq '[.[] | .createdAt | fromdateiso8601 | tostring] | join(" ")' 2>/dev/null)" || pend="?"
        if [ "$pend" = "?" ]; then
            say "    could not check what is queued behind it (gh run list --workflow $wf --status pending failed)"
        else
            behind=0
            for n in $pend; do [ "$n" -le "$born" ] || behind=$((behind + 1)); done
            if [ "$behind" = 1 ]; then say "    1 later run is queued behind it, and starts only once this one ends"
            elif [ "$behind" -gt 1 ]; then say "    $behind later runs are queued behind it, and start only once this one ends"; fi
        fi
        if [ -n "$v" ] && [ -n "$newest" ] && semver_ok "$v" && [ "$(ver_cmp "$newest" "$v")" = 1 ]; then
            say "    stale: v$newest supersedes $v; reject it, do not approve it (approving runs it for its old commit)"
        elif [ "$waited" -ge "$STALE_WAIT_SECONDS" ]; then
            say "    stale: it has waited more than $(dur "$STALE_WAIT_SECONDS"); approve it only if ${v:-its commit} is still what to ship, else reject it (approving runs it for its old commit)"
        fi
    done
}

# The release before (the header's "The release before"): what is
# unfinished of it, one reason per entry of UNFINISHED, with what to wait
# for; and in BUILT_ON, when origin/prod holds a release that failed before
# it was tagged, the note that the next release carries it. $1 is origin's
# tags, as `git ls-remote --tags` prints them. Fails, saying why in
# UNFINISHED_ERR, when GitHub cannot be read.
UNFINISHED=()
BUILT_ON=""
UNFINISHED_ERR=""
unfinished() {
    local newest prod_tip prod_v main_v main_pin run state url
    UNFINISHED=()
    BUILT_ON=""
    newest="$(newest_tag "$1")"
    prod_tip="$(g rev-parse -q --verify "refs/remotes/origin/$PROD^{commit}" 2>/dev/null || true)"
    prod_v=""
    if [ -n "$prod_tip" ]; then prod_v="$(version_at "$prod_tip")"; fi
    main_v="$(version_at origin/main)"
    main_pin="$(pin_at origin/main)"
    if [ -n "$prod_v" ] && semver_ok "$prod_v" && { [ -z "$newest" ] || [ "$(ver_cmp "$prod_v" "$newest")" = 1 ]; }; then
        run="$(deploy_run "$prod_tip")" \
            || { UNFINISHED_ERR="cannot read Deploy prod's runs on origin/$PROD's tip (gh run list --workflow deploy-prod.yml)"; return 1; }
        state="${run%% *}"
        url="${run#* }"
        case "$state" in
            "")
                UNFINISHED+=("origin/$PROD holds $prod_v, which is not tagged yet, and Deploy prod has no run on origin/$PROD's tip yet: wait for Deploy prod to release $prod_v (tag v$prod_v, then carry it to main)") ;;
            completed/success)
                UNFINISHED+=("origin/$PROD holds $prod_v, which is not tagged yet, though its Deploy prod run passed ($url): run Deploy prod again on $PROD to tag and carry it") ;;
            completed/*)
                BUILT_ON="origin/$PROD holds $prod_v, whose Deploy prod run ended ${state#completed/} before tagging it ($url): this release is cut on top of it, and its carry takes $prod_v's changes to main with its own (Deploy prod refuses to run $prod_v again while this release's pull request is open)" ;;
            *)
                UNFINISHED+=("origin/$PROD holds $prod_v, which is not tagged yet: its Deploy prod run is ${state%/*} ($url); wait for it to tag v$prod_v and carry it to main") ;;
        esac
    fi
    if [ -n "$newest" ] && { ! semver_ok "$main_v" || [ "$(ver_cmp "$main_v" "$newest")" = -1 ] \
        || ! semver_ok "$main_pin" || [ "$(ver_cmp "$main_pin" "$newest")" = -1 ]; }; then
        UNFINISHED+=("v$newest is tagged, but origin/main is at ${main_v:-no version} with the plugins pinned to ${main_pin:-nothing}: the carry of $newest (Deploy prod's carry job, the pull request carry/$newest into main) has not reached main; wait for it to merge, or run Deploy prod again if its run failed (docs/usage.md, \"Releasing\")")
    fi
    return 0
}

CUR="" WT="" PROD_TIP="" PROD_VERSION="" PHASE=1 REMOTE_RB="" RB_REF="" REL_COMMIT="" PR_STATE="" PR_URL=""
# Reads the state the steps are judged by; fails, saying why in
# REFRESH_ERR, when origin or GitHub cannot be read.
refresh() {
    local out
    # The release branch's worktree, and the version it is at.
    WT="$(branch_worktree)"
    CUR=""
    if [ -n "$WT" ]; then CUR="$(bash "$WT/scripts/check-version.sh" --print 2>/dev/null || true)"; fi
    PROD_TIP="$(g rev-parse -q --verify "refs/remotes/origin/$PROD^{commit}" 2>/dev/null || true)"
    PROD_VERSION=""
    if [ -n "$PROD_TIP" ]; then PROD_VERSION="$(version_at "$PROD_TIP")"; fi
    # Merged once origin's prod carries this version (Deploy prod releases
    # it from there); preparing until then.
    PHASE=1
    if [ -n "$PROD_VERSION" ] && [ "$PROD_VERSION" = "$V" ]; then PHASE=2; fi
    out="$(g ls-remote origin "refs/heads/$RB")" \
        || { REFRESH_ERR="cannot read origin (git ls-remote origin)"; return 1; }
    REMOTE_RB="$(awk -v b="refs/heads/$RB" '$2 == b { print $1 }' <<< "$out")"
    # The release branch: here, or else origin's copy.
    RB_REF=""
    if has_ref "refs/heads/$RB"; then RB_REF="refs/heads/$RB"
    elif [ -n "$REMOTE_RB" ] && has_ref "refs/remotes/origin/$RB"; then RB_REF="refs/remotes/origin/$RB"; fi
    # The release commit: the one on the release branch after origin/prod.
    REL_COMMIT=""
    if [ "$PHASE" = 1 ] && [ -n "$RB_REF" ] && [ -n "$PROD_TIP" ]; then
        REL_COMMIT="$(subject_in "$REL_SUBJECT" "$PROD_TIP..$RB_REF")"
    fi
    # The pull request, once the branch is on origin and until prod has it.
    PR_STATE=""
    PR_URL=""
    if [ "$PHASE" = 1 ] && [ -n "$REMOTE_RB" ]; then
        out="$(pr_state)" || { REFRESH_ERR="cannot read the pull requests from $RB (gh pr list)"; return 1; }
        PR_STATE="${out%% *}"
        PR_URL="${out#* }"
    fi
}

# --- step 1: preflight ------------------------------------------------------------

PROBLEMS=()
problem() { PROBLEMS+=("$1"); }

check_tools() {
    local t
    for t in git gh just python3 curl; do
        command -v "$t" >/dev/null 2>&1 || problem "$t is not on PATH"
    done
    command -v bazelisk >/dev/null 2>&1 || command -v bazel >/dev/null 2>&1 \
        || problem "neither bazelisk nor bazel is on PATH (just bazel-sync runs Bazel)"
}

check_version() {
    local remote tags t old
    if ! semver_ok "$V"; then
        problem "$V is not a release version (X.Y.Z)"
        return 0
    fi
    remote="$(g ls-remote --tags --refs origin 'v*')" || { problem "cannot list origin's tags"; return 0; }
    tags="$( { g tag -l 'v*'; awk '{ sub("refs/tags/", "", $2); print $2 }' <<< "$remote"; } | sort -u)"
    for t in $tags; do
        [[ $t =~ ^v[0-9]+\.[0-9]+\.[0-9]+(-.*)?$ ]] || continue
        [ "$t" != "$TAG" ] || continue
        case "$(ver_cmp "${t#v}" "$V")" in
            1) problem "$V is not newer than the tag $t" ;;
            0) [[ $t == *-* ]] || problem "$V is not newer than the tag $t" ;;
        esac
    done
    # Merged, the release is Deploy prod's, which tags it.
    [ -n "$PROD_TIP" ] && [ "$PHASE" = 1 ] || return 0
    if grep -qxF "$TAG" <<< "$tags"; then
        problem "the tag $TAG exists, but origin/$PROD is at ${PROD_VERSION:-an unknown version}, not $V"
    fi
    if [ -n "$PROD_VERSION" ] && [ "$(ver_cmp "$PROD_VERSION" "$V")" = 1 ]; then
        problem "origin/$PROD is at $PROD_VERSION, newer than $V"
    fi
    if old="$(subject_in "$REL_SUBJECT" origin/main)" && [ -n "$old" ]; then
        problem "origin/main has a \"$REL_SUBJECT\" commit already ($old), but origin/$PROD is not at $V"
    fi
    if [ -n "$WT" ]; then
        if [ -z "$CUR" ]; then problem "$RB's versions disagree, in $WT (scripts/check-version.sh)"
        elif [ "$(ver_cmp "$CUR" "$V")" = 1 ]; then problem "$RB is at $CUR, newer than $V"; fi
    fi
}

# While the release is still to prepare, the checkout the script runs from
# is on main, at origin/main's commit:
# the script and the scripts it runs are then the ones the release ships,
# and nothing unpushed or behind is mistaken for what is released. Its
# uncommitted changes and untracked files are not read.
check_checkout() {
    local branch head main
    branch="$(g symbolic-ref --quiet --short HEAD 2>/dev/null || true)"
    if [ "$branch" != main ]; then
        problem "this checkout ($ROOT) is on ${branch:-no branch (a detached HEAD)}, not main: run just release from a checkout of main"
        return 0
    fi
    head="$(g rev-parse HEAD)"
    main="$(g rev-parse --verify --quiet origin/main || true)"
    [ "$head" = "$main" ] || problem "this checkout's main (${head:0:12}) is not origin/main (${main:0:12}): bring it level (git pull --ff-only, or push what it adds through a pull request) and run this again"
}

# In the release branch's worktree, uncommitted changes and untracked
# files: refused, but for the changes a step makes while it waits for its
# commit. The checkout the script runs from is not read.
check_clean() {
    local dirty untracked
    [ -n "$WT" ] || return 0
    untracked="$(w ls-files --others --exclude-standard)"
    [ -z "$untracked" ] || problem "untracked files in $WT: $(echo "$untracked" | tr '\n' ' ')"
    dirty="$(w diff --name-only HEAD)"
    [ -n "$dirty" ] || return 0
    # The bump (4-6) on the release branch.
    if [ "$CUR" = "$V" ] && [ -z "$REL_COMMIT" ]; then return 0; fi
    problem "uncommitted changes in $WT: $(echo "$dirty" | tr '\n' ' ')"
}

# Preparing: the release branch, where there is one, holds
# origin/prod and adds only merges of origin/main and the release commit.
check_prepare() {
    local i subject
    [ -n "$RB_REF" ] || return 0
    if ! g merge-base --is-ancestor "$PROD_TIP" "$RB_REF"; then
        problem "$RB does not hold origin/$PROD's tip: origin/$PROD has moved on since the branch was cut"
        return 0
    fi
    if [ -n "$REMOTE_RB" ] && { ! has_ref "$REMOTE_RB" || ! g merge-base --is-ancestor "$REMOTE_RB" "$RB_REF"; }; then
        problem "origin's $RB has commits the local $RB lacks (git -C ${WT:-<its worktree>} pull --ff-only, or git branch -D $RB)"
    fi
    i=0
    while IFS= read -r subject; do
        [ -n "$subject" ] || continue
        case "$i:$subject" in
            "0:$MERGE_SUBJECT") ;;
            "0:$REL_SUBJECT") i=1 ;;
            *)
                problem "$RB has a commit that is not this release's: \"$subject\""
                break ;;
        esac
    done < <(g log --reverse --topo-order --format=%s "$PROD_TIP..$RB_REF" --not origin/main)
    case "$PR_STATE" in
        MERGED) problem "the pull request $PR_URL is merged, but origin/$PROD is at ${PROD_VERSION:-an unknown version}, not $V" ;;
    esac
}

# Until the pull request is open: the release before this one finished
# (the header's "The release before"). Once it is open, CI's `version`
# job judges the branch instead (scripts/check-release-current.sh).
check_before() {
    local remote r
    remote="$(g ls-remote --tags --refs origin 'v*')" || { problem "cannot list origin's tags"; return 0; }
    unfinished "$remote" || { problem "$UNFINISHED_ERR"; return 0; }
    for r in ${UNFINISHED[@]+"${UNFINISHED[@]}"}; do problem "the release before is not finished: $r"; done
    if [ -n "$BUILT_ON" ]; then say "  note: $BUILT_ON"; fi
}

preflight() {
    check_tools
    command -v git >/dev/null 2>&1 || return 0
    resolve_repo
    g fetch --quiet --no-tags origin main || problem "cannot fetch main from origin"
    if ! g fetch --quiet --no-tags origin "$PROD"; then
        problem "cannot fetch $PROD from origin: releases come from a $PROD branch (docs/prod.md)"
    fi
    if g ls-remote --exit-code origin "refs/heads/$RB" >/dev/null 2>&1; then
        g fetch --quiet --no-tags origin "+refs/heads/$RB:refs/remotes/origin/$RB" || problem "cannot fetch $RB from origin"
    fi
    refresh || problem "$REFRESH_ERR"
    # While the run has steps of its own to do: one that only says where a
    # release is (its pull request open, or merged) runs from anywhere.
    if [ "$PHASE" = 1 ] && [ "$PR_STATE" != OPEN ]; then check_checkout; fi
    if [ -n "${PROD_TIP:-}" ] && [ "$PHASE" = 1 ]; then
        check_clean
        check_prepare
        if [ "$PR_STATE" != OPEN ]; then check_before; fi
    fi
    check_version
    if command -v gh >/dev/null 2>&1 && ! gh auth status >/dev/null 2>&1; then
        problem "gh is not signed in (gh auth login)"
    fi
    # Merged, nothing is committed here.
    [ "$PHASE" = 2 ] || check_signing
}

# --- steps 2-10 -------------------------------------------------------------------

TITLES=(
    [2]="Make the release branch, in a worktree of its own"
    [3]="Merge main into it"
    [4]="Bump the version"
    [5]="Sync Bazel with Cargo"
    [6]="Check the version files"
    [7]="Commit the release"
    [8]="Push the release branch, then remove the worktree"
    [9]="Open the pull request into $PROD"
    [10]="Merge the pull request (you, on GitHub)"
)
COMMANDS=(
    [2]="git worktree add -b $RB $WT_SHOWN origin/$PROD"
    [3]="git merge -S origin/main -m \"$MERGE_SUBJECT\""
    [4]="scripts/bump-version.sh $V"
    [5]="just bazel-sync, until it changes nothing (at most 4 runs)"
    [6]="scripts/check-version.sh"
    [7]="git commit -S -a -m \"$REL_SUBJECT\""
    [8]="git push origin $RB; git worktree remove $WT_SHOWN; git branch -D $RB"
    [9]="gh pr create --base $PROD --head $RB"
    [10]="once CI and staging pass, merge it (Create a merge commit) and approve Deploy prod's deploy: the merge releases it"
)

# done_N: whether step N is done, from the state refresh read. Once origin's
# prod is at this version, every step is.
done_2() { [ "$PHASE" = 2 ] || [ -n "$WT" ] || done_8; }
done_3() {
    [ "$PHASE" = 2 ] || [ -n "$REL_COMMIT" ] && return 0
    [ -n "$RB_REF" ] || return 1
    [ -n "$(subject_in "$MERGE_SUBJECT" "$PROD_TIP..$RB_REF")" ] || g merge-base --is-ancestor origin/main "$RB_REF"
}
done_4() { [ "$PHASE" = 2 ] || [ -n "$REL_COMMIT" ] || { [ -n "$WT" ] && [ "$CUR" = "$V" ]; }; }
done_5() { [ "$PHASE" = 2 ] || [ -n "$REL_COMMIT" ]; }
done_6() { done_5; }
done_7() { done_5; }
done_8() {
    [ "$PHASE" = 2 ] && return 0
    [ -n "$REL_COMMIT" ] && [ -n "$REMOTE_RB" ] && g merge-base --is-ancestor "$REL_COMMIT" "$REMOTE_RB" 2>/dev/null
}
done_9() { [ "$PHASE" = 2 ] || { done_8 && { [ "$PR_STATE" = OPEN ] || [ "$PR_STATE" = MERGED ]; }; }; }
done_10() { [ "$PHASE" = 2 ]; }

worktree_digest() { { w diff HEAD; w status --porcelain=v1 -uall; } | cksum; }

# Refuses to push commit range $1 of the release branch's worktree unless
# each of its commits is signed.
all_signed() {
    local c
    for c in $(w rev-list "$@"); do
        is_signed_commit "$c" && continue
        say "  $c (\"$(g log -1 --format=%s "$c")\") carries no signature; not pushing it."
        if [ "$c" = "$(w rev-parse HEAD)" ]; then
            say "  Sign it (git -C $WT commit --amend -S --no-edit), then run this again."
        else
            say "  It is not the newest commit; signing it rewrites what follows, so sign it by hand, in $WT."
        fi
        return 1
    done
}

# Checks the release branch out in a worktree of its own, WT_HOME: the
# local branch, origin's, or a new one from origin/prod. The checkout this
# runs from stays as it is.
step_2() {
    g worktree prune
    mkdir -p "$(dirname "$WT_HOME")"
    if has_ref "refs/heads/$RB"; then g worktree add -q "$WT_HOME" "$RB"
    elif [ -n "$REMOTE_RB" ]; then g worktree add -q --track -b "$RB" "$WT_HOME" "origin/$RB"
    else g worktree add -q --no-track -b "$RB" "$WT_HOME" "origin/$PROD"; fi
    say "  $RB is checked out in $WT_HOME"
}
# Merges origin/main in, signed: main carries every earlier release's
# version and pin (the carry, in Deploy prod), so the version files agree.
# The branch starts at origin/prod's tip, so the pull request's merge into
# prod changes nothing it holds: the merge's tree is the head's, the one CI
# and staging tested (scripts/find-candidate.sh refuses any other).
#
# Where prod and main changed the same lines, and main is at prod's
# version, the merge takes main's (-X theirs), and says in which files. The
# carry puts a release's changes on main as one commit of its own, not
# prod's commits, so git takes lines main has changed again since for
# changed on both sides; main at prod's version has prod's release carried,
# so its lines are the newer. While main is at another version, prod holds
# a release whose carry has not reached main, and lines both changed may be
# prod's alone: that merge, like one git cannot settle by lines (a file
# one side changed and the other removed), stops the run to be made by hand.
# Preflight lets a cut reach that state only when prod's release failed
# before it was tagged (check_before), so the new release carries it.
step_3() {
    local files prod_v main_v
    w fetch --quiet --no-tags origin main
    if w merge-base --is-ancestor origin/main HEAD; then say "  $RB has origin/main already"; return 0; fi
    if ! w merge -S --no-ff -q -m "$MERGE_SUBJECT" origin/main; then
        files="$(w diff --name-only --diff-filter=U | tr '\n' ' ' | sed 's/ $//')"
        w merge --abort 2>/dev/null || true
        prod_v="$(version_at "origin/$PROD")"
        main_v="$(version_at origin/main)"
        if [ -n "$prod_v" ] && [ "$prod_v" = "$main_v" ] && w merge -S --no-ff -q -X theirs -m "$MERGE_SUBJECT" origin/main; then
            tell "  prod and origin/main changed the same lines in: ${files:-(see the log)}; the merge takes origin/main's there"
            is_signed_commit "$(w rev-parse HEAD)" || { say "  the merge carries no signature"; return 1; }
            return 0
        fi
        w merge --abort 2>/dev/null || true
        say "  the merge of origin/main into $RB conflicts in: ${files:-(see the log)}"
        if [ "$prod_v" != "$main_v" ]; then
            say "  (origin/$PROD is at ${prod_v:-an unknown version} and origin/main at ${main_v:-an unknown version}: $PROD holds a release not carried to main,"
            say "  so lines both changed are not taken from main unseen)"
        fi
        say "  Merge by hand in $WT, signed and with this subject:"
        say "    git -C $WT merge -S origin/main -m \"$MERGE_SUBJECT\""
        say "  resolve, then commit it signed (git commit -S; git does not carry -S past a conflict),"
        say "  then run this again."
        return 1
    fi
    is_signed_commit "$(w rev-parse HEAD)" || { say "  the merge carries no signature"; return 1; }
}
step_4() { bash "$WT/scripts/bump-version.sh" "$V"; }
step_5() {
    local before after n
    for n in 1 2 3 4; do
        before="$(worktree_digest)"
        say "  just bazel-sync (run $n)"
        detail "run $n"
        (cd "$WT" && logged just bazel-sync)
        after="$(worktree_digest)"
        if [ "$before" = "$after" ]; then return 0; fi
    done
    say "  just bazel-sync still changed files on its 4th run"
    return 1
}
# The gates run in CI, on the pull request; this checks only that the
# version files agree before they are committed.
step_6() { (cd "$WT" && logged bash scripts/check-version.sh); }
step_7() {
    say "  committing:"
    w status --short | sed 's/^/    /'
    w commit -S -a -q -m "$REL_SUBJECT"
    is_signed_commit "$(w rev-parse HEAD)" || { say "  the commit carries no signature"; return 1; }
}
# Pushes the release branch: the commits of its own (the merges and the
# release commit) are signed; main's it brings along are on origin already.
# Then the worktree step 2 made goes, with the local branch: origin has it.
# A worktree the branch was checked out in already is left as it was.
step_8() {
    w fetch --quiet --no-tags origin main
    all_signed "$PROD_TIP..HEAD" --not origin/main || return 1
    w push origin "refs/heads/$RB:refs/heads/$RB"
    [ "$WT" = "$WT_HOME" ] || return 0
    if g worktree remove --force "$WT" && g branch -q -D "$RB"; then
        say "  removed $WT and the local $RB"
    else
        say "  could not remove $WT (git worktree remove --force $WT; git branch -D $RB)"
    fi
}
step_9() {
    local url
    url="$(gh pr create --base "$PROD" --head "$RB" --title "$REL_SUBJECT" --body "$(pr_body)")"
    tell "  the pull request: $url"
}
pr_body() {
    cat <<EOF
Clax $V: \`origin/$PROD\` with \`origin/main\` merged in and the version bumped (\`scripts/release.sh $V\`).

This pull request is staging (docs/prod.md, "Releasing"):

- [ ] CI passes on it.
- [ ] Staging (\`staging.yml\`) deployed this pull request's own instance, which it comments here, the release candidate's binaries and the landing page's reel built from this commit; it was tried there.
- [ ] Merge with a merge commit (not squash or rebase). Deploy prod then waits for the owner's approval, deploys clax.dev from the candidate staging tested, publishes $TAG, carries the release and the plugins' pin to \`main\` and publishes the Pi package.
EOF
    changelog
}
# The release's changelog, for the pull request's body: what origin's
# release branch holds that origin/prod, the release before, does not. A
# changelog that cannot be made is left out, and said: the pull request
# is opened without it.
changelog() {
    local text
    if text="$(cd "$ROOT" && bash scripts/release-changelog.sh notes "origin/$PROD" "origin/$RB" 2>&1)"; then
        printf '\n# Changes\n\n%s\n' "$text"
    else
        tell "  no changelog could be made, so the pull request's body has none: $text" >&2
    fi
}
# --- no version: the current release and the next ones ------------------------------

# The patch, minor and major versions after X.Y.Z $1.
next_versions() {
    local x y z
    IFS=. read -r x y z <<< "$1"
    echo "$x.$y.$((z + 1)) $x.$((y + 1)).0 $((x + 1)).0.0"
}
# Prints the current release and the versions that may follow it.
versions() {
    local remote t url newest prod_v main_v main_pin cur open patch minor major r
    resolve_repo
    if [ "${#PROBLEMS[@]}" -gt 0 ]; then say "release.sh: ${PROBLEMS[0]}"; exit 1; fi
    g fetch --quiet --no-tags origin main "$PROD" || { say "release.sh: cannot fetch main and $PROD from origin"; exit 1; }
    remote="$(g ls-remote --tags --refs origin 'v*')" || { say "release.sh: cannot list origin's tags"; exit 1; }
    newest="$(newest_tag "$remote")"
    prod_v="$(version_at "origin/$PROD")"
    main_v="$(version_at origin/main)"
    main_pin="$(pin_at origin/main)"
    cur="$newest"
    if [ -n "$prod_v" ] && semver_ok "$prod_v" && { [ -z "$cur" ] || [ "$(ver_cmp "$prod_v" "$cur")" = 1 ]; }; then cur="$prod_v"; fi
    if [ -n "$cur" ]; then say "The current release: $cur"; else say "No release yet."; fi
    if [ -n "$newest" ]; then t="v$newest"; else t="none"; fi
    say "  origin's newest release tag: $t"
    if [ -n "$prod_v" ] && [ "$prod_v" != "$newest" ]; then
        say "  origin/$PROD: $prod_v, not tagged yet (Deploy prod tags it)"
    else
        say "  origin/$PROD: ${prod_v:-?}"
    fi
    say "  origin/main: ${main_v:-?}, the plugins pinned to ${main_pin:-nothing}"
    open="$(gh pr list --base "$PROD" --state open --json headRefName,url \
        --jq '.[] | select(.headRefName | startswith("release/")) | "\(.headRefName) \(.url)"' 2>/dev/null)" || open=""
    while read -r t url; do
        [ -n "$t" ] || continue
        say "  under way: $t, $url (just release ${t#release/} says where it is)"
    done <<< "$open"
    unfinished "$remote" || UNFINISHED=("unknown: $UNFINISHED_ERR")
    for r in ${UNFINISHED[@]+"${UNFINISHED[@]}"}; do say "  unfinished: $r"; done
    if [ -n "$BUILT_ON" ]; then say "  note: $BUILT_ON"; fi
    waiting "$newest"
    read -r patch minor major <<< "$(next_versions "${cur:-0.0.0}")"
    say ""
    if [ "${#UNFINISHED[@]}" -gt 0 ]; then
        say "The next release, once the one before is finished (until then a cut is refused), one of:"
    else
        say "The next release, one of:"
    fi
    say "  just release $patch    a patch"
    say "  just release $minor    a minor release"
    say "  just release $major    a major release"
    say "Each is a dry run; add $ACT_FLAG to cut it."
}

# --- main -------------------------------------------------------------------------

if [ -z "$V" ]; then
    versions
    exit 0
fi

# Lists steps 2-10, done or to do, with the estimate of the time they take;
# NEXT is the first step to do.
overview() {
    local n left=0 from
    say ""
    say "The steps run in order, each once the one before it is done (origin/$PROD is at ${PROD_VERSION:-?})."
    NEXT=""
    for n in $(seq 2 "$LAST"); do
        case "$n" in
            2)
                if [ -n "$WT" ]; then say "  Here, in $WT, where $RB is checked out already:"
                else say "  Here, in a worktree of its own, $WT_SHOWN; the checkout you run this from is left as it is:"; fi ;;
            9) say "  On GitHub:" ;;
            10) say "     CI and staging (staging.yml) run on the pull request, at once." ;;
        esac
        if [ -z "$NEXT" ] && "done_$n" 2>/dev/null; then
            say "  $n. [done] ${TITLES[n]}: ${COMMANDS[n]}"
        else
            NEXT="${NEXT:-$n}"
            left=$((left + WEIGHTS[n]))
            say "  $n. [todo] ${TITLES[n]}: ${COMMANDS[n]}"
        fi
    done
    say "  Then Deploy prod runs on the merge, each job once those it follows are done:"
    say "     candidate           the candidate staging tested, found and verified"
    say "     reel                after candidate: the landing page's reel staging built and showed, verified"
    say "     deploy              after both, and your approval: clax.dev, from the candidate, with that reel"
    say "     publish, teardown   at once, after deploy: the tag $TAG and its release, as a draft; the pull request's staging instance"
    say "     fleet               after publish: the clax-fleet image of $TAG, and clax-fleet.yaml on the draft"
    say "     release             after fleet: the GitHub release $TAG, published"
    say "     carry               after release: the release and the plugins' pin, onto main"
    say "     pi                  after carry: the Pi package, on npm"
    if [ "$LEARNED_FROM" -gt 0 ]; then
        from="the steps' durations in $LEARNED_FROM earlier run log(s) under target/release/"
    else
        from="typical durations; later runs learn from their logs"
    fi
    say "Estimated: $(about "$TOTAL_W") in all, $(about "$left") for the steps to do ($from; the review and Deploy prod not counted)."
    say ""
}

# The end of the preparation: the pull request waits for the owner.
prepared() {
    say ""
    say "The release is prepared: the pull request ${PR_URL:-from $RB} into $PROD, which is staging:"
    say "staging.yml deploys its own instance and comments the address there. Once CI and staging"
    say "pass, merge it on GitHub with a merge commit (Create a merge commit, not squash or rebase),"
    say "and approve Deploy prod's deploy: it deploys clax.dev from the candidate staging tested,"
    say "publishes $TAG, carries the release and its pin to main and publishes the Pi package."
}

# Once origin's prod carries this version, the merge has released it, in
# Deploy prod: the run there to watch.
released() {
    local url
    url="$(gh run list --workflow deploy-prod.yml --commit "$PROD_TIP" --limit 1 --json url --jq '.[0].url // ""' 2>/dev/null)" || url=""
    say ""
    say "origin/$PROD is at $V: its merge releases it, in GitHub Actions (Deploy prod), with nothing to"
    say "run here. The run: ${url:-none on $PROD_TIP yet (gh run list --workflow deploy-prod.yml --repo $GH_REPO)}"
}

learn_weights
TOTAL_W="$(total_weight)"
T0="$(now)"
if [ "$ACT" = 0 ]; then
    say "Dry run: nothing is changed. Run with $ACT_FLAG to release."
    say ""
fi
say "Step 1: preflight"
preflight
if [ "${#PROBLEMS[@]}" -gt 0 ]; then
    for p in "${PROBLEMS[@]}"; do say "  FAIL: $p"; done
    if [ "$ACT" = 1 ] || ! semver_ok "$V"; then
        say "release.sh: preflight failed; nothing was changed."
        exit 1
    fi
elif [ "$PHASE" = 1 ]; then
    say "  ok: preparing $V from origin/$PROD (at ${PROD_VERSION:-?}) and origin/main ($GH_REPO), gh signed in, $V newer than every tag, signing works"
fi
# Merged already: the release is Deploy prod's, and a run says where.
if [ "${#PROBLEMS[@]}" = 0 ] && [ "$PHASE" = 2 ]; then
    released
    exit 0
fi
# Its pull request open already: the release waits for the owner, and a
# run says where, changing nothing.
if [ "${#PROBLEMS[@]}" = 0 ] && [ "$PHASE" = 1 ] && [ "$PR_STATE" = OPEN ]; then
    prepared
    exit 0
fi
PREFLIGHT_S=$(($(now) - T0))

if [ "$ACT" = 0 ]; then
    overview
    if [ "${#PROBLEMS[@]}" -gt 0 ]; then
        say "Preflight failed: fix the above first. Nothing was changed."
        exit 1
    fi
    say "A run with $ACT_FLAG starts at step $NEXT. Nothing was changed."
    waiting "$(newest_tag "$(g ls-remote --tags --refs origin 'v*' 2>/dev/null)")"
    exit 0
fi

mkdir -p "$ROOT/target/release"
LOGGING=1
HB_DIR="$(mktemp -d)"
say "== $(date -u +%Y-%m-%dT%H:%M:%SZ) release.sh $V in $ROOT; the log: $LOG"
overview
say "Starting at step $NEXT. Each step's output goes to the log$([ "$VERBOSE" = 1 ] && echo ", and here (--verbose)")."
printf '== step 1 of %d ran %ds\n' "$LAST" "$PREFLIGHT_S" >> "$LOG"
DONE_W="${WEIGHTS[1]}"
# The state preflight read holds until a step runs: a step found done
# changes nothing.
STALE=0
for n in $(seq 2 "$LAST"); do
    if [ "$STALE" = 1 ] && ! refresh; then
        say "release.sh: $REFRESH_ERR before step $n; run \`$RESUME\` again to resume."
        exit 1
    fi
    STEP="$n"
    if "done_$n" 2>/dev/null; then
        DONE_W=$((DONE_W + WEIGHTS[n]))
        say "[$(pct "$DONE_W")%] step $n/$LAST ${TITLES[n]}: done already"
        continue
    fi
    # Step 10 is the owner's: the run ends here until the merge.
    if [ "$n" = 10 ]; then
        prepared
        exit 0
    fi
    say "[$(pct "$DONE_W")%] step $n/$LAST ${TITLES[n]}: ${COMMANDS[n]}"
    STEP_START="$(now)"
    STALE=1
    start_ticker
    set +e
    if [ "$VERBOSE" = 1 ]; then
        (set -e; "step_$n")
    else
        (set -e; IN_LOG=1; "step_$n") >> "$LOG" 2>&1
    fi
    rc=$?
    set -e
    stop_ticker
    if [ "$rc" != 0 ]; then
        if [ "$VERBOSE" = 0 ]; then
            printf '\nThe last 50 lines of %s:\n' "$LOG"
            tail -n 50 "$LOG"
        fi
        say ""
        say "release.sh: step $n (${TITLES[n]}) failed."
        say "Fix the cause, then run \`$RESUME\` again: it resumes at the first step not done."
        say "The log: $LOG"
        exit 1
    fi
    printf '== step %d of %d ran %ds\n' "$n" "$LAST" $(($(now) - STEP_START)) >> "$LOG"
    DONE_W=$((DONE_W + WEIGHTS[n]))
done
