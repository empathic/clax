#!/usr/bin/env bash
# Checks scripts/check-access-writers.sh against product code that uses a
# store writer kept for tests and test code that may.
set -euo pipefail
cd "$(dirname "$0")/.."
d="$(mktemp -d)"; trap 'rm -rf "$d"' EXIT
mkdir -p "$d/crate/src/helpers" "$d/crate/tests" "$d/crate/benches"
printf '[package]\nname = "fixture"\n' > "$d/crate/Cargo.toml"
fails=0
expect() { # expect flagged|pass FILE [CONTENT]: checks FILE, under $d/crate
    if [ $# -gt 2 ]; then printf '%s\n' "$3" > "$d/crate/$2"; fi
    if scripts/check-access-writers.sh "$d/crate/$2" >/dev/null 2>&1; then got=pass; else got=flagged; fi
    if [ "$got" = "$1" ]; then echo "PASS: $2 $1"; else echo "FAIL: $2 expected $1, got $got"; fails=1; fi
}
expect flagged src/product.rs 'pub fn share(st: &Store) { st.share_artifact_for_test(&ctx, "a", "b").unwrap(); }'
expect flagged src/link.rs 'fn open(st: &Store) -> Result<()> { st.set_link_access_for_test(&ctx, "a", None) }'
expect flagged src/site.rs 'fn site(st: &Store) { Store::set_site_open_to_world_for_test(st, &aid, true).ok(); }'
expect flagged src/general.rs 'fn general(st: &Store) { st.set_general_access_for_test(&ctx, "a", None, None).ok(); }'
expect flagged src/after.rs '#[cfg(test)]
mod tests {
    fn t(st: &Store) { st.share_artifact_for_test(&ctx, "a", "b").unwrap(); }
}
fn product(st: &Store) { st.share_artifact_for_test(&ctx, "a", "b").unwrap(); }'
expect flagged src/not_test.rs '#[cfg(not(test))]
fn product(st: &Store) { st.share_artifact_for_test(&ctx, "a", "b").unwrap(); }'
expect pass src/mod_block.rs 'pub fn product() {}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    #[test]
    fn shares() { st().share_artifact_for_test(&ctx, "a", "{").unwrap(); }
}'
expect pass src/test_fn.rs '#[cfg(test)]
fn fixture(st: &Store) { st.set_general_access_for_test(&ctx, "a", None, None).unwrap(); }'
expect pass src/all_test.rs '#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests { fn t(st: &Store) { st.set_link_access_for_test(&ctx, "a", None).unwrap(); } }'
expect pass tests/api.rs 'fn t(st: &Store) { st.set_site_open_to_world_for_test(&aid, true).unwrap(); }'
expect pass benches/bench.rs 'fn b(st: &Store) { st.share_artifact_for_test(&ctx, "a", "b").unwrap(); }'
printf '%s\n' 'pub mod product;' '#[cfg(test)]' '#[warn(clippy::disallowed_methods)]' 'mod matrix;' \
    '#[cfg(test)]' '#[path = "helpers/fixtures.rs"]' 'mod fixtures;' > "$d/crate/src/lib.rs"
printf '%s\n' 'mod nested;' 'fn t(st: &Store) { st.share_artifact_for_test(&ctx, "a", "b").unwrap(); }' > "$d/crate/src/matrix.rs"
mkdir -p "$d/crate/src/matrix"
expect pass src/matrix.rs
expect pass src/matrix/nested.rs 'fn n(st: &Store) { st.set_link_access_for_test(&ctx, "a", None).unwrap(); }'
expect pass src/helpers/fixtures.rs 'fn f(st: &Store) { st.set_general_access_for_test(&ctx, "a", None, None).unwrap(); }'
# shellcheck disable=SC2016 # backquotes of a doc comment, not a command
expect pass src/definition.rs '    /// Shares it; [`Store::set_general_access_for_test`] without `listed`.
    // Product code calls change_access, never share_artifact_for_test().
    #[doc(hidden)]
    pub fn share_artifact_for_test(&self, ctx: &AuditCtx) -> Result<()> {
        self.set_general_access_for_test(ctx, "a", None, None).map(drop)
    }
    pub fn other(&self) -> &str { "share_artifact_for_test(" }'
exit "$fails"
