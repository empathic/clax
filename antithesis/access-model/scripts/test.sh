#!/usr/bin/env bash
# Runs the access model's lints and tests in a container, so nothing is
# built in the checkout: its build and registry live in two Docker volumes.
#
#   antithesis/access-model/scripts/test.sh [cargo test arguments]
#
# For example `scripts/test.sh -- --nocapture` prints each search's bounds
# and counts. Four searches run at once (RUST_TEST_THREADS), so that their
# states fit in a Docker VM of 8 GB.
set -euo pipefail
export RUST_TEST_THREADS="${RUST_TEST_THREADS:-4}"
here="$(cd "$(dirname "$0")/.." && pwd)"
image="${RUST_IMAGE:-rust:1-slim}"
docker run --rm \
  -v "$here":/src \
  -v clax-access-model-target:/target \
  -v clax-access-model-registry:/usr/local/cargo/registry \
  -e CARGO_TARGET_DIR=/target -e DEPTH -e WALKS -e RUST_TEST_THREADS \
  -w /src "$image" sh -c '
    set -e
    rustup component add clippy rustfmt >/dev/null 2>&1 || true
    cargo fmt --check
    cargo clippy --all-targets -- -D warnings
    cargo test --release "$@"
  ' sh "$@"
