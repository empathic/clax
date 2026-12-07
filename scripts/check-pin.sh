#!/usr/bin/env bash
# Checks that scripts/ensure-clax.sh's PINNED_VERSION and SHA256_* match the
# repository's release state (git tags and HEAD):
#   - On an unpinned release checkout (no v* tags, checkout > newest v* tag,
#     or checkout == newest v* tag at the exact tagged commit HEAD == v<newest>^{commit}):
#     PINNED_VERSION and every SHA256_* must be empty.
#   - Otherwise (main, feature PRs, carry/*):
#     PINNED_VERSION must equal the newest v* tag and all four SHA256_* must
#     be 64 lowercase hex digits.
# Exits 0 and prints a status line on pass; exits 1 with a diagnostic on fail.
set -uo pipefail
cd "$(dirname "$0")/.." || exit 1

pin="$(sed -n 's/^PINNED_VERSION="\(.*\)"$/\1/p' scripts/ensure-clax.sh)"
checkout="$(scripts/check-version.sh --print 2>/dev/null || sed -n 's/^CLAX_VERSION="\(.*\)"$/\1/p' scripts/ensure-clax.sh)"

all_sha_empty() {
    ! grep -E '^SHA256_[A-Z0-9_]+="[^"]+"$' scripts/ensure-clax.sh >/dev/null
}
all_sha_valid() {
    local n
    n="$(grep -cE '^SHA256_[A-Z0-9_]+="[0-9a-f]{64}"$' scripts/ensure-clax.sh || true)"
    [ "$n" = 4 ]
}

if [ "$(git rev-parse --is-shallow-repository 2>/dev/null)" = true ]; then
    echo "the pin cannot be checked against the release tags in a shallow clone; fetch the history and tags (actions/checkout with fetch-depth: 0)" >&2
    exit 1
fi

newest="$(git tag -l 'v*' | grep -E '^v[0-9]+\.[0-9]+\.[0-9]+$' | sed 's/^v//' | sort -t. -k1,1n -k2,2n -k3,3n | tail -1)"
checkout_base="${checkout%%-*}"
unpinned_release=0
if [ -z "$newest" ]; then
    unpinned_release=1
elif [ -n "$checkout_base" ]; then
    higher="$(printf '%s\n%s\n' "$checkout_base" "$newest" | sort -t. -k1,1n -k2,2n -k3,3n | tail -1)"
    if [ "$checkout_base" != "$newest" ] && [ "$higher" = "$checkout_base" ]; then
        unpinned_release=1
    elif [ "$checkout_base" = "$newest" ]; then
        head_sha="$(git rev-parse HEAD 2>/dev/null || true)"
        tag_sha="$(git rev-parse "v$newest^{commit}" 2>/dev/null || true)"
        if [ -n "$head_sha" ] && [ "$head_sha" = "$tag_sha" ]; then
            unpinned_release=1
        fi
    fi
fi

if [ "$unpinned_release" = 1 ]; then
    if [ -n "$pin" ]; then
        echo "this checkout (${checkout:-unknown}) is an unpinned release state, but the wrapper pins clax $pin; clear PINNED_VERSION and SHA256_* (scripts/bump-version.sh)" >&2
        exit 1
    elif ! all_sha_empty; then
        echo "this checkout (${checkout:-unknown}) has PINNED_VERSION=\"\" but a non-empty SHA256_* in scripts/ensure-clax.sh" >&2
        exit 1
    elif [ -z "$newest" ]; then
        echo "no release is tagged yet, and none is pinned"
    else
        echo "unpinned release checkout ($checkout) leaves PINNED_VERSION and SHA256_* empty"
    fi
elif [ "$pin" = "$newest" ]; then
    if ! all_sha_valid; then
        echo "the wrapper pins clax $pin but lacks four 64-hex SHA256 checksums; run scripts/pin-release.sh v$pin" >&2
        exit 1
    fi
    echo "the plugins pin the newest release, v$pin"
else
    echo "the plugins pin '${pin:-nothing}', but the newest release tag is v$newest; run scripts/pin-release.sh v$newest" >&2
    exit 1
fi
