# syntax=docker/dockerfile:1
# The workload driver, for linux/amd64 with Antithesis coverage
# instrumentation. Built from antithesis/clax-fleet:
#
#   docker build --platform linux/amd64 -f driver/Dockerfile -t clax-fleet-driver:antithesis .
#
# The build stage runs on the builder's own architecture and cross-compiles
# to x86_64. `--build-arg COVERAGE=1` leaves the Antithesis instrumentation
# out, for the local loop.

FROM --platform=$BUILDPLATFORM rust:1-trixie AS build
RUN apt-get update \
    && apt-get install -y --no-install-recommends \
       gcc-x86-64-linux-gnu libc6-dev-amd64-cross binutils \
    && rm -rf /var/lib/apt/lists/* \
    && rustup target add x86_64-unknown-linux-gnu
ENV CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=x86_64-linux-gnu-gcc \
    CC_x86_64_unknown_linux_gnu=x86_64-linux-gnu-gcc \
    AR_x86_64_unknown_linux_gnu=x86_64-linux-gnu-ar
WORKDIR /src
COPY driver/Cargo.toml driver/Cargo.lock ./
COPY driver/src src
ARG COVERAGE=
# The rustflags are those of the Antithesis docs' Rust instrumentation page
# (/docs/reference/sdk/rust/instrumentation/).
RUN --mount=type=cache,id=clax-driver-registry,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=clax-driver-target-${COVERAGE:-sancov},target=/src/target,sharing=locked \
    set -eu; \
    if [ -n "$COVERAGE" ]; then set --; else \
      set -- --config 'target.x86_64-unknown-linux-gnu.rustflags = ["-Ccodegen-units=1", "-Cpasses=sancov-module", "-Cllvm-args=-sanitizer-coverage-level=3", "-Cllvm-args=-sanitizer-coverage-trace-pc-guard", "-Cllvm-args=-sanitizer-coverage-pc-table", "-Clink-args=-Wl,--build-id"]'; \
    fi; \
    cargo build --release --locked \
      --config 'build.target = "x86_64-unknown-linux-gnu"' \
      --config 'profile.release.debug = true' \
      "$@"; \
    mkdir -p /out /symbols; \
    cp target/x86_64-unknown-linux-gnu/release/driver target/x86_64-unknown-linux-gnu/release/worker /out/; \
    cp /out/driver /out/worker /symbols/; \
    if [ -z "$COVERAGE" ]; then \
      x86_64-linux-gnu-nm /symbols/driver | grep -q ' T antithesis_load_libvoidstar'; \
      x86_64-linux-gnu-readelf -S /symbols/driver | grep -q __sancov_guards; \
      x86_64-linux-gnu-readelf -S /symbols/driver | grep -q __sancov_pcs; \
    fi; \
    test "$(x86_64-linux-gnu-readelf -S /symbols/driver | grep -c debug_info)" -gt 0

FROM debian:trixie-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl jq \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /out/driver /out/worker /usr/local/bin/
COPY --from=build /symbols /symbols
COPY driver/first_start_workload driver/serial_driver_wait /opt/antithesis/test/v1/main/
RUN chmod 755 /opt/antithesis/test/v1/main/*
CMD ["/usr/local/bin/driver"]
