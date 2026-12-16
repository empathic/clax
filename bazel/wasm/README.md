# The hosted Worker under Bazel

`crates/clax-worker` (the Cloudflare Worker) and `crates/clax-worker/vfs`
(its SQLite VFS) are members of the root Cargo workspace. Natively they build
for their tests and clippy, like every crate; the Worker ships only for
`wasm32-unknown-unknown`. This directory holds what Bazel needs for that
target.

## Two crate universes

`@crates` resolves the whole workspace, as `cargo test --workspace` does,
for the native and mobile platforms. It cannot also serve wasm32:
crate_universe keeps one feature list per crate and platform for the whole
workspace, so wasm32 would get the daemon's features (tokio's `full`,
reqwest's `blocking`), and a proc macro, built once per host, would get the
features the Worker's graph asks of it in native builds too (rmcp-macros'
`local`, which leaves `Send` off the MCP tools' futures and breaks
`clax-mcp` natively).

`@crates_wasm` resolves what `cargo build -p clax-worker --target
wasm32-unknown-unknown` resolves, and nothing else. Its specs,
`crates.MODULE.bazel`, are one `crate.spec` per third-party crate that build
reaches, at its `Cargo.lock` version with the features Cargo gives it; its
lockfile, `Cargo.lock` here, is the root one pruned to them.
`scripts/bazel-sync.sh` derives both (`scripts/bazel-derive.py
wasm-specs`), and its `--check` fails when a crate's features there differ
from Cargo's (`WASM_EXTRA`), when the pruned lockfile holds a version the
root one does not, or when the wasm-bindgen CLI is not the version of the
crate.

No workspace crate is a spec. crate_universe builds a path crate's
repository over its source directory and writes its generated
`BUILD.bazel` there, over the crate's own.

For each workspace crate the Worker builds, `bazel/workspace.bzl` lists its
wasm32 dependencies (`wasm_path_deps`, `wasm_deps`, `wasm_proc_macro_deps`:
those whose `cfg()` holds on wasm32 and that its default features turn on),
and `cargo_package()` declares `<lib>_wasm` (and, for the Worker's cdylib,
`<lib>_wasm_shared`) from the same sources: a second target rather than a
`select` on `<lib>`'s dependencies, since `all_crate_deps()` is itself a
`select` and selects do not nest.

## C for wasm32

ring and sqlite-wasm-rs compile C. cc-rs reads `CC_wasm32_unknown_unknown`
and `AR_wasm32_unknown_unknown`; the annotations in `MODULE.bazel` set them
to the clang and llvm-ar of [wasi-sdk](https://github.com/WebAssembly/wasi-sdk)
25 (LLVM 19.1.5, the major version of the NDK r28c's clang), through
`c_tools.bzl`. `tools.MODULE.bazel` pins its release for macOS and Linux,
each on arm64 and x86-64, by checksum, and `BUILD.bazel` selects the one for
the machine the build script runs on, as it does wasm-bindgen's, wasm-opt's
and esbuild's: a build that runs its actions on Linux workers from a Mac
gets Linux's (`--config=remote-linux`).

The build script reads only clang's own headers (its resource directory):
both crates bring the rest (ring passes `-nostdlibinc`, sqlite-wasm-rs has a
musl shim). The repositories delete wasi-sdk's sysroot (`share/`), so its
WASI libc headers are not on the search path either; what the actions read
from a release is `bin/clang`, `bin/llvm-ar`, the LLVM and clang shared
libraries in `lib/` and `lib/clang/19/include`. LLVM 19.1's generic wasm32
CPU, unlike the NDK's pre-release 19.0.1, turns on multivalue and
reference-types, which rustc's wasm32 target turns on too.

Each release is about 105 MB (macOS) or 115 MB (Linux) to download. A build
fetches the one its build scripts run on; `bazel query` over `deps(//...)`
(`scripts/affected-tests.sh`) loads every branch of the select, and so
fetches all four once into the repository cache, as it does each tool
`tools.MODULE.bazel` pins.

## The bundle

`//crates/clax-worker:bundle` (`worker.bzl`) builds `clax_worker_wasm_shared`
for wasm32 with the root `Cargo.toml`'s `worker-release` profile (opt-level
"z", fat LTO, one codegen unit), then runs `worker_bundle.mjs`: worker-build
0.8.7's steps after rustc (wasm-bindgen, wasm-opt, the producers section,
the shim, esbuild) with the tools `tools.MODULE.bazel` pins.
`crates/clax-worker/build.sh` builds it and links
`target/clax-worker/build`, which `wrangler.jsonc`'s `main` names, to
Bazel's output; without Bazel it runs worker-build into that directory.

`//crates/clax-worker:bundle_fast` (`build.sh --fast`) is the same Worker
for a stand-in on this machine (`just clax-dev-local`, `just onboarding`,
`just remote-e2e`): opt-level 1, no LTO and no wasm-opt, so a change to one
crate recompiles that crate and those above it in parallel. It is several
times the size Cloudflare takes and is never deployed.

The web UI the Worker embeds is `//web:dist` built for the host
(`host_files.bzl`): it builds with Node, which has no wasm32 toolchain.

`//bazel/wasm:check` builds every `<lib>_wasm` with warnings denied:
`scripts/check-wasm.sh` under Bazel.
