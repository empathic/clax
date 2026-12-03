# syntax=docker/dockerfile:1
# clax-fleet for Antithesis: the release binary of deploy/Dockerfile, built
# for linux/amd64 with Antithesis coverage instrumentation and the
# assertions of antithesis.patch, on the same Debian release and toolchain.
# Built from the repository root:
#
#   docker build --platform linux/amd64 -f antithesis/clax-fleet/sut/Dockerfile -t clax-fleet:antithesis .
#
# The build stage runs on the builder's own architecture and cross-compiles
# to x86_64, so an arm64 machine does not compile under emulation. The web
# UI is left out (web/dist holds only .gitkeep): the workload speaks the
# API. `--build-arg COVERAGE=1` builds for local coverage (llvm-cov) in
# place of the Antithesis instrumentation.

FROM --platform=$BUILDPLATFORM rust:1.94.0-bookworm AS build
ARG BUILDARCH
RUN dpkg --add-architecture amd64 \
    && apt-get update \
    && apt-get install -y --no-install-recommends \
       gcc-x86-64-linux-gnu g++-x86-64-linux-gnu libc6-dev-amd64-cross binutils patch \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src
# The pinned toolchain alone, without the wasm and iOS targets
# rust-toolchain.toml adds for other builds.
ENV RUSTUP_TOOLCHAIN=1.94.0 \
    CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=x86_64-linux-gnu-gcc \
    CC_x86_64_unknown_linux_gnu=x86_64-linux-gnu-gcc \
    CXX_x86_64_unknown_linux_gnu=x86_64-linux-gnu-g++ \
    AR_x86_64_unknown_linux_gnu=x86_64-linux-gnu-ar
RUN rustup target add x86_64-unknown-linux-gnu \
    && rustup component add llvm-tools-preview
COPY . .
RUN patch -p1 < antithesis/clax-fleet/sut/antithesis.patch
# The commit /status reports; scripts/build.sh passes the checkout's.
ARG CLAX_BUILD_COMMIT=0000000
ARG COVERAGE=
# One codegen unit per crate needs a few GB for the largest crates: few
# enough jobs to fit a laptop's container VM. Line tables are the debug
# info the symbol catalog reads.
ARG JOBS=3
# The rustflags are those of the Antithesis docs' Rust instrumentation page
# (/docs/reference/sdk/rust/instrumentation/, compile-time: the release
# profile has no LTO). Cargo.lock gains the two Antithesis crates here, so
# the build is not --locked.
RUN --mount=type=cache,id=clax-antithesis-registry,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=clax-antithesis-target-${COVERAGE:-sancov},target=/src/target,sharing=locked \
    set -eu; \
    if [ -n "$COVERAGE" ]; then \
      export RUSTFLAGS="-Cinstrument-coverage -Cllvm-args=-runtime-counter-relocation"; \
      set --; \
    else \
      set -- --config 'target.x86_64-unknown-linux-gnu.rustflags = ["-Ccodegen-units=1", "-Cpasses=sancov-module", "-Cllvm-args=-sanitizer-coverage-level=3", "-Cllvm-args=-sanitizer-coverage-trace-pc-guard", "-Cllvm-args=-sanitizer-coverage-pc-table", "-Clink-args=-Wl,--build-id"]'; \
    fi; \
    CLAX_BUILD_COMMIT="$CLAX_BUILD_COMMIT" cargo build --release -p clax-fleet -j "$JOBS" \
      --config 'build.target = "x86_64-unknown-linux-gnu"' \
      --config 'profile.release.debug = "line-tables-only"' \
      "$@"; \
    mkdir -p /out /symbols; \
    cp target/x86_64-unknown-linux-gnu/release/clax-fleet /out/; \
    cp /out/clax-fleet /symbols/; \
    if [ -z "$COVERAGE" ]; then \
      x86_64-linux-gnu-nm /symbols/clax-fleet | grep -q ' T antithesis_load_libvoidstar'; \
      x86_64-linux-gnu-readelf -S /symbols/clax-fleet | grep -q __sancov_guards; \
      x86_64-linux-gnu-readelf -S /symbols/clax-fleet | grep -q __sancov_pcs; \
    fi; \
    test "$(x86_64-linux-gnu-readelf -S /symbols/clax-fleet | grep -c debug_info)" -gt 0

# The runtime of deploy/Dockerfile, with the tools `snouty runs exec` needs
# to look at a pod: curl, jq and sqlite3.
FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates tini curl jq sqlite3 procps \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --home-dir /var/lib/clax --create-home clax \
    && mkdir -p /coverage && chown 10001 /coverage
COPY --from=build /out/clax-fleet /usr/local/bin/clax-fleet
COPY --from=build /symbols /symbols
USER 10001
WORKDIR /var/lib/clax
EXPOSE 7480 7481
VOLUME ["/var/lib/clax"]
ENTRYPOINT ["/usr/bin/tini", "--", "/usr/local/bin/clax-fleet"]
CMD ["serve"]
