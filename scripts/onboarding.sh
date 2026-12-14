#!/usr/bin/env bash
# `just onboarding [--keep] [--as-clax-dev] [--port <8788-8797>]`: both sides of
# onboarding in one terminal. It starts clax.dev's stand-in
# (demo/clax-dev-local.ts --no-reel, on --port when given) with its output in
# target/onboarding/stand-in.log, shows that output until the stand-in is up
# (its address and sign-in links), then runs this checkout's dev Clax in the
# foreground (`just watch`). When that ends, it stops the stand-in by its
# PID.
#
# Without --as-clax-dev the stand-in is any other hosted Clax: an agent asks
# in the dev Clax before it connects, and the Start here page says so. With
# it the stand-in is clax.dev: its pages read as clax.dev's (the stand-in's
# own --as-clax-dev), and target/onboarding/public-origin names it for
# `just dev <harness>`, whose debug build then signs in to it as an agent
# does to clax.dev (CLAX_PUBLIC_ORIGIN). The file is removed on exit.
#
# Each run starts both sides over, as a new person meets them: the
# stand-in's data (its own --fresh) and this checkout's dev home, which is
# deleted only when it is the home scripts/dev-home.sh derives for this
# checkout (fresh_home_ok) and no daemon answers on its port. --keep keeps
# both, with their sign-in and connection.
set -euo pipefail
cd "$(dirname "$0")/.."
. scripts/dev-home.sh

usage() { echo "usage: just onboarding [--keep] [--as-clax-dev] [--port <8788-8797>]" >&2; exit 2; }
fresh=1
as_clax_dev=""
stand_in_port=""
stand_in_args=(--no-reel)
while [ $# -gt 0 ]; do
    case "$1" in
        --keep) fresh=""; shift ;;
        --as-clax-dev) as_clax_dev=1; stand_in_args+=(--as-clax-dev); shift ;;
        --port)
            [ $# -ge 2 ] || usage
            case "$2" in 878[89] | 879[0-7]) ;; *) usage ;; esac
            stand_in_port="$2"
            stand_in_args+=(--port "$2")
            shift 2
            ;;
        *) usage ;;
    esac
done
# Before anything is deleted: the stand-in cannot start on a taken port.
if [ -n "$stand_in_port" ] && nc -z localhost "$stand_in_port" >/dev/null 2>&1; then
    echo "clax onboarding: port $stand_in_port is taken; pass another --port, or none for the first free one" >&2
    exit 1
fi

watch_settings
if [ -n "$fresh" ]; then
    stand_in_args+=(--fresh)
    if ! fresh_home_ok "$DEV_HOME"; then
        echo "clax onboarding: starting over deletes only this checkout's own dev home ($DEV_DEFAULT_HOME), not $DEV_HOME; pass --keep to keep it" >&2
        exit 1
    fi
    stop_orphan_daemon "$DEV_HOME"
    port="$(home_port "$DEV_HOME")"
    if [ -n "$port" ] && curl -fsS "http://localhost:$port/healthz" >/dev/null 2>&1; then
        echo "clax onboarding: a daemon answers on port $port, which $DEV_HOME records; stop it first (just stop)" >&2
        exit 1
    fi
    rm -rf -- "$DEV_HOME"
    echo "clax onboarding: starting over: removed the dev home $DEV_HOME (--keep keeps it and the stand-in's data)"
fi

log="$PWD/target/onboarding/stand-in.log"
public="$PWD/target/onboarding/public-origin"
mkdir -p "${log%/*}"
: >"$log"
rm -f "$public"
node demo/clax-dev-local.ts "${stand_in_args[@]}" >"$log" 2>&1 &
stand_in=$!

cleanup() {
    trap - EXIT
    trap '' INT TERM HUP
    rm -f "$public"
    if kill -0 "$stand_in" 2>/dev/null; then
        echo "clax onboarding: stopping the stand-in (pid $stand_in)"
        kill "$stand_in" 2>/dev/null || true
        # It stops its Worker first, which may take up to 20 s.
        for _ in $(seq 1 300); do
            kill -0 "$stand_in" 2>/dev/null || return 0
            sleep 0.1
        done
        kill -9 "$stand_in" 2>/dev/null || true
    fi
}
trap cleanup EXIT
trap 'exit 130' INT TERM HUP

# Shows what the log gained since the last call.
shown=0
show() {
    local size
    size="$(wc -c <"$log" | tr -d ' ')"
    if [ "$size" -gt "$shown" ]; then
        dd if="$log" bs=1 skip="$shown" count="$((size - shown))" 2>/dev/null
        shown="$size"
    fi
}
# The stand-in's last line once it is up.
until grep -qx 'Ctrl-C stops it\.' "$log"; do
    if ! kill -0 "$stand_in" 2>/dev/null; then
        show
        echo "clax onboarding: the stand-in exited; its output is in $log" >&2
        exit 1
    fi
    show
    sleep 0.5
done
show
if [ -n "$as_clax_dev" ]; then
    # The port the stand-in took, which is the first free one without --port.
    port="$(sed -n -e "/^Starting clax.dev's Worker on :/{" -e "s/^Starting clax.dev's Worker on :\([0-9]*\).*/\1/p" -e q -e "}" "$log")"
    [ -n "$port" ] || { echo "clax onboarding: the stand-in's port is not in $log" >&2; exit 1; }
    echo "http://localhost:$port" >"$public"
fi
echo
echo "clax onboarding: the stand-in's further output goes to $log. It stops when the dev Clax below exits."
if [ -n "$as_clax_dev" ]; then
    echo "clax onboarding: the stand-in is clax.dev to its pages and to an agent started with \`just dev <harness>\`."
else
    echo "clax onboarding: the stand-in is any other hosted Clax (--as-clax-dev makes it clax.dev). Start an agent with \`just dev <harness>\`."
fi
echo

scripts/watch.sh
