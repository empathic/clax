#!/bin/sh
# Bazel's workspace status (.bazelrc, --workspace_status_command): values
# from outside the tree that a target takes as an input. A stable key's
# value is in bazel-out/stable-status.txt, and a stamped target (stamp = 1)
# that reads it reruns when it changes, and only then.
#
#   STABLE_CLAX_NEWEST_RELEASE  the newest vX.Y.Z tag, without the v; empty
#                               with no tag or no git (a copy of the tree);
#                               `shallow` in a shallow clone, which cannot
#                               know (//scripts:plugins_pin fails on it)
if [ "$(git rev-parse --is-shallow-repository 2>/dev/null)" = true ]; then
    newest=shallow
else
    newest="$(git tag -l 'v*' 2>/dev/null | grep -E '^v[0-9]+\.[0-9]+\.[0-9]+$' | sed 's/^v//' |
        sort -t. -k1,1n -k2,2n -k3,3n | tail -n 1)"
fi
echo "STABLE_CLAX_NEWEST_RELEASE $newest"
