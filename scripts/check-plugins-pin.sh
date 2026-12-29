#!/usr/bin/env bash
# The plugins run the newest release: the pin (PINNED_VERSION in
# scripts/ensure-clax.sh, which scripts/pin-release.sh writes) is the newest
# v* tag, with a checksum for every target. With no tag yet, nothing may be
# pinned.
#
#   scripts/check-plugins-pin.sh NEWEST_FILE WRAPPER
#
# NEWEST_FILE holds the newest tag without its v, as
# scripts/workspace-status.sh finds it (//scripts:newest_release); `shallow`
# when the clone cannot know. Under Bazel this is //scripts:plugins_pin,
# which reruns when the wrapper or the newest tag changes.
set -uo pipefail

newest="$(cat "$1")"
wrapper="$2"
pin="$(sed -n 's/^PINNED_VERSION="\(.*\)"$/\1/p' "$wrapper")"

if [ "$newest" = shallow ]; then
    echo "FAIL: the pin cannot be checked against the release tags in a shallow clone; fetch the history and tags (actions/checkout with fetch-depth: 0)"
    exit 1
elif [ -z "$newest" ] && [ -z "$pin" ]; then
    echo "PASS: no release is tagged yet, and none is pinned"
elif [ -z "$newest" ]; then
    echo "FAIL: the wrapper pins clax $pin, but no v* tag exists; pin a published release with scripts/pin-release.sh"
    exit 1
elif [ "$pin" = "$newest" ]; then
    if grep -q '^SHA256_[A-Z0-9_]*=""$' "$wrapper"; then
        echo "FAIL: the wrapper pins clax $pin but lacks a target's SHA256; run scripts/pin-release.sh v$pin"
        exit 1
    fi
    echo "PASS: the plugins pin the newest release, v$pin"
else
    echo "FAIL: the plugins pin '${pin:-nothing}', but the newest release tag is v$newest; run scripts/pin-release.sh v$newest"
    exit 1
fi
