#!/usr/bin/env bash
# Fails, one line per finding, when product Rust code uses one of the store
# writers kept for tests (WRITERS in scripts/check-access-writers.py:
# Store::share_artifact_for_test, set_general_access_for_test,
# set_site_open_to_world_for_test and set_link_access_for_test). They
# change a clax's access rows without asking its access store, so a
# product call would leave the rows and the store's record disagreeing;
# product code changes access through clax_http::access_host::change_access
# and the `*_answered` / `*_pending` writers.
#
# Test code may use them: a file under a crate's tests/ or benches/
# directory (beside its Cargo.toml), a file of clax-testkit or
# clax-fake-exe, an item under `#[cfg(test)]` (or `#[cfg(all(test, …))]`),
# a file whose whole content is `#![cfg(test)]`, and a file that is the
# body of a `#[cfg(test)] mod name;` declaration (`name.rs` or
# `name/mod.rs`, or the path its `#[path = "…"]` names) with the files
# declared from inside it; and the body of one of the writers. A definition
# (`fn name`) and a mention in a comment or a string are not uses.
#
# With file arguments, checks those files (for trying the check out), each
# with its crate's other sources read for their `mod` declarations;
# without, every Rust source under crates/.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
if [ $# -gt 0 ]; then
    exec python3 "$here/check-access-writers.py" "$@"
fi
cd "$here/.."
sources=()
while IFS= read -r -d '' f; do sources+=("$f"); done \
    < <(find crates -name "*.rs" -not -path "*/target/*" -not -path "*/node_modules/*" -print0 | sort -z)
python3 "$here/check-access-writers.py" ${sources[@]+"${sources[@]}"}
