"""Builds a Cargo package's targets the way Cargo does.

A package's BUILD.bazel calls cargo_package(). The package's facts (version,
targets, default features, path dependencies, its build script, its own
lints) come from bazel/workspace.bzl, which
scripts/bazel-sync.sh derives from `cargo metadata`; its third-party
dependencies come from its Cargo.toml through crate_universe; and its sources
are globbed. So a BUILD file changes only for what Cargo knows by convention
and Bazel must be told: which files outside `src/` a target reads.
"""

load("@crates//:defs.bzl", "aliases", "all_crate_deps")
load("@rules_rust//cargo:defs.bzl", "cargo_build_script")
load("@bazel_skylib//rules:native_binary.bzl", "native_test")
load("@rules_rust//rust:defs.bzl", "rust_binary", "rust_library", "rust_shared_library", "rust_static_library", "rust_test")
load(":workspace.bzl", "CRATES", "WORKSPACE_RUSTC_FLAGS")

_CLAX = "//crates/clax-cli:clax"
_CLAX_WARM = "//crates/clax-cli:clax_warm"
_CLAX_TEST = "//crates/clax-cli:clax_test"
_CLAX_TEST_WARM = "//crates/clax-cli:clax_test_warm"
_TESTKIT = "//crates/clax-testkit:clax_testkit"

def cargo_package(
        compile_data = [],
        test_compile_data = [],
        test_data = [],
        test_data_of = {},
        tests_use_clax = [],
        tests_use_full_clax = [],
        test_env = {},
        shard_counts = {},
        split_tests = {},
        split_lib_test = {},
        build_script_env = {},
        build_script_data = [],
        staticlib = False,
        cdylib = False,
        disable_pipelining = False,
        deps_not_on = {},
        dep_overrides = {},
        test_dep_overrides = {},
        lib_variants = {},
        bin_variants = {},
        lib_test_uses_testkit = False,
        visibility = ["//visibility:public"]):
    """Declares the library, binaries, build script and tests of the Cargo
    package here.

    Targets, with <lib> the library's crate name:
      <lib>                 the library (tests link it too: no crate turns on
                            another's features for tests)
      <lib>_lib_test        its unit tests (with `split_lib_test`, those no
                            group takes, beside `<lib>_lib_test__<g>`)
      <bin>                 each binary, under Cargo's name for it
      <bin>_bin_test        each binary's unit tests
      <test>                each [[test]] target, under its name
      build_script          the build script, when there is one
      <lib>_static          with `staticlib`: the library as a C static
                            library (lib<lib>.a: the crate and every
                            dependency in one archive)
      <lib>_shared          with `cdylib`: the library as a C shared
                            library (lib<lib>.so or .dylib)
      <lib>_wasm            for a crate the hosted Worker builds (bazel/
                            wasm/README.md): the library for wasm32, its
                            third-party dependencies from @crates_wasm
      <lib>_wasm_shared     the same, with `cdylib`, as a wasm module

    Args:
      compile_data: files outside `src/` that the library and binaries read
        while they compile (include_str!, rust-embed).
      test_compile_data: the same, for the tests only.
      test_data: files the tests read while they run. Paths built from
        CARGO_MANIFEST_DIR resolve as they do under Cargo.
      test_data_of: {test name (as tests_use_clax names it): files}: what
        that test target alone reads while it runs, beside test_data, so
        an edit to them reruns it and no other.
      tests_use_clax: the test targets (by name, including `<lib>_lib_test`
        and `<bin>_bin_test`) that run the `clax` binary without needing
        embedded plugins: they get `//crates/clax-cli:clax_test`, its
        warm-up stamp and CLAX_TEST_BIN.
      tests_use_full_clax: the test targets (including individual split
        targets such as `integration__plugins`) that need the full `clax`
        binary with embedded plugins (`//crates/clax-cli:clax`, `:clax_warm`).
        Takes precedence over `tests_use_clax`.
      test_env: environment variables for every test.
      shard_counts: {test name: shards}.
      split_tests: {[[test]] name: {"groups": N, "dedicated": {suffix: [mod, ...]}}}:
        the modules of tests/ (every one a module of that test's root, which
        checks it), each gated in the root by
        `#[cfg(any(not(clax_split), clax_split = "<module>"))]`, are dealt
        in name order into N test targets, `<test>__1` … `<test>__N`, with
        the root's own tests in the first; `common` is in all. Optional
        `dedicated` groups pull named modules out of the round-robin pool into
        `<test>__<suffix>` targets (for example `integration__plugins`) so
        only those targets take narrow `test_data_of` or `tests_use_full_clax`.
        Each target compiles and links its modules alone, so they build and
        run in parallel, and an edit to one test file rebuilds one target.
        N trades that against what every test binary repeats: codegen of the
        shared dependencies' generics, and a link.
      split_lib_test: {"groups": [[<filter>, …], …], "reruns": {<run>:
        {"env": {…}, "args": […]}}}: the library's unit tests run as one
        test binary in several targets, each given its share by libtest's
        filters. The g-th group (from 2) is `<lib>_lib_test__<g>`: the tests
        whose names hold one of its filters (a module's `<m>::`) and none
        of an earlier group's. `<lib>_lib_test` runs the rest, so every
        test runs in exactly one target, and a new module runs there until
        a group names it. Each rerun runs the same shares again, with `env`
        added and `args` after the filters, as `<lib>_<run>_test__1` … .
      build_script_env: environment for the build script ($(execpath) works).
      build_script_data: files the build script reads.
      staticlib: also declare `<lib>_static`, a rust_static_library of the
        library's sources and dependencies, for a host app to link
        (crates/clax-embed, on iOS).
      cdylib: also declare `<lib>_shared`, a rust_shared_library of the
        library's sources and dependencies, for a host app to load
        (crates/clax-embed).
      disable_pipelining: build the library's metadata and its rlib in one
        action, not two. For a crate whose compile reads paths under the
        action's own sandbox (crates/clax-embedded: rust-embed's folders
        come from its build script's absolute paths, which differ in every
        sandbox): its two actions would give it two crate hashes, and a
        library compiled against the metadata could not be linked with the
        rlib ("can't find crate").
      deps_not_on: {path dependency label: [constraint_value labels]}: a
        dependency left out on those platforms, as a Cargo
        `[target.'cfg(...)'.dependencies]` table leaves it out
        (crates/clax-server's QuickJS sandbox on Android and iOS).
      dep_overrides: {path dependency label: replacement label}: substitutes
        a Bazel-only library variant for a path dependency on this package's
        targets (for example `//crates/clax-embedded:clax_embedded_no_plugins`
        in `clax-embed` and `clax-fleet`).
      test_dep_overrides: same as `dep_overrides`, applied only to `[[test]]`
        integration test targets (so `clax-cli`'s integration tests do not
        link full `clax_embedded` while `clax` and `clax_bin_test` still do).
      lib_variants: {variant_name: {...}}: additional Bazel-only `rust_library`
        targets built from the library's sources with overridden build script,
        compile data, rustc flags, pipelining or visibility (no `*_lib_test`).
      bin_variants: {variant_name: {"bin": name, ...}}: additional Bazel-only
        `rust_binary` targets built from a Cargo binary's sources with
        overridden path dependencies or visibility (no `*_bin_test`).
      lib_test_uses_testkit: link crates/clax-testkit into the library's
        unit tests too, for a crate the testkit does not depend on
        (crates/clax-worker, whose unit tests drive the daemon in process).
      visibility: the library's and binaries' visibility.
    """
    package = native.package_name()
    crate = CRATES[package]

    # Every Rust source of the crate, for source scans (//scripts:no_unsafe).
    native.filegroup(
        name = "rust_sources",
        srcs = native.glob(["**/*.rs"], allow_empty = True),
        visibility = ["//visibility:public"],
    )

    # The crate's manifest, for the layering check (//scripts:crate_layers).
    native.filegroup(
        name = "manifest",
        srcs = ["Cargo.toml"],
        visibility = ["//visibility:public"],
    )

    # The manifest itself, for the release script test (bazel/release_files.bzl):
    # scripts/bump-version.sh reads which crates take the workspace version.
    native.exports_files(["Cargo.toml"], visibility = ["//visibility:public"])
    features = crate["default_features"]
    lib = crate["lib"]

    rustc_env = {
        # rules_rust's default is the sandbox's absolute path at compile
        # time: gone when a test runs, and different in every build, so it
        # would poison the shared cache. The package's path from the
        # workspace root is stable, and tests run from the workspace root.
        "CARGO_MANIFEST_DIR": package,
        "CARGO_PKG_NAME": crate["name"],
        "CARGO_PKG_VERSION": crate["version"],
        # No cargo runs under Bazel; a test's fallback that would run it
        # fails loudly (docs/bazel.md, "Differences from Cargo").
        "CARGO": "/nonexistent/cargo-under-bazel",
        # Every Bazel build names no commit: Bazel builds are not stamped,
        # so one commit's outputs stay cached for the next
        # (docs/bazel.md, "Differences from Cargo").
        "CLAX_BUILD_COMMIT": "unknown",
    }
    # The cfg names and features Cargo declares to rustc's check-cfg.
    check_cfg = [
        "--check-cfg=cfg(docsrs,test)",
        "--check-cfg=cfg(feature,values(%s))" % ",".join(['"%s"' % f for f in crate["features"]]),
    ]
    # The workspace's lints, or the crate's own [lints.rust] when it has
    # one (only crates/clax-embed: scripts/check-no-unsafe.sh).
    lint_flags = crate.get("lint_flags", WORKSPACE_RUSTC_FLAGS)
    rustc_flags = lint_flags + check_cfg + ["--cfg", "clax_embedded"] + select({
        # Cargo's dev profile keeps line tables, which panics and
        # backtraces use (docs/bazel.md, "Differences from Cargo").
        "//bazel:fastbuild": ["-Cdebuginfo=line-tables-only"],
        "//conditions:default": [],
    })
    common = dict(
        aliases = aliases(),
        edition = crate["edition"],
        version = crate["version"],
        rustc_env = rustc_env,
        rustc_flags = rustc_flags,
    )

    build_deps = []
    if crate["has_build_script"]:
        cargo_build_script(
            name = "build_script",
            srcs = ["build.rs"],
            build_script_env = {"CLAX_BUILD_COMMIT": "unknown"} | build_script_env,
            data = build_script_data,
            edition = crate["edition"],
            deps = all_crate_deps(build = True),
            proc_macro_deps = all_crate_deps(build_proc_macro = True),
            rustc_flags = lint_flags + check_cfg,
            version = crate["version"],
        )
        build_deps = [":build_script"]

    normal_deps = _resolve_deps(crate["deps"], deps_not_on, dep_overrides, package, all_crate_deps(normal = True) + build_deps)
    test_normal_deps = _resolve_deps(crate["deps"], deps_not_on, dep_overrides | test_dep_overrides, package, all_crate_deps(normal = True) + build_deps)
    macros = all_crate_deps(proc_macro = True)
    dev_deps = crate["dev_deps"] + all_crate_deps(normal_dev = True)

    # The testkit serves integration tests only: it depends on the crates it
    # tests, so a unit test that linked it would wait for its crate's own
    # library to compile first.
    unit_dev_deps = dev_deps if lib_test_uses_testkit else [d for d in dev_deps if d != _TESTKIT]
    dev_macros = all_crate_deps(proc_macro_dev = True)
    srcs = native.glob(["src/**/*.rs"])
    src_data = native.glob(
        ["src/**"],
        exclude = ["src/**/*.rs", "**/.qual"],
        allow_empty = True,
    ) + compile_data

    # An integration test compiles no generated file, so its sources stay
    # in the source tree, where its includes of other crates' files resolve.
    own_data = native.glob(
        ["src/**"],
        exclude = ["src/**/*.rs", "**/.qual"],
        allow_empty = True,
    )

    # Every test may read its crate's own files, as tests under Cargo do.
    own_files = native.glob(
        ["src/**", "tests/**"],
        exclude = ["**/.qual"],
        allow_empty = True,
    ) + ["Cargo.toml"]

    def test_kwargs(name, integration = False, uses_clax = None, base_name = None):
        data = own_files + test_data + test_data_of.get(name, [])
        if base_name and base_name != name:
            data = data + test_data_of.get(base_name, [])
        # The daemons the tests start keep their homes unseeded.
        env = {"CLAX_GALLERY__QUICKSTART": "false"} | test_env
        if name in tests_use_full_clax or uses_clax in tests_use_full_clax:
            data += [_CLAX, _CLAX_WARM]
            env["CLAX_TEST_BIN"] = "$(rootpath %s)" % _CLAX
        elif name in tests_use_clax or uses_clax in tests_use_clax:
            data += [_CLAX_TEST, _CLAX_TEST_WARM]
            env["CLAX_TEST_BIN"] = "$(rootpath %s)" % _CLAX_TEST
        kwargs = dict(
            common,
            # A test may include the crate's own sources (include_str!).
            compile_data = _uniq((own_data if integration else src_data) + srcs + test_compile_data),
            data = data,
            env = env,
        )
        shards = shard_counts.get(name, shard_counts.get(base_name) if base_name else None)
        if shards:
            kwargs["shard_count"] = shards
        return kwargs

    if lib:
        rust_library(
            name = lib,
            srcs = srcs,
            compile_data = src_data,
            crate_features = features,
            crate_name = lib,
            crate_root = crate["lib_root"],
            disable_pipelining = disable_pipelining,
            proc_macro_deps = macros,
            visibility = visibility,
            deps = normal_deps,
            **common
        )
        for variant_name, spec in lib_variants.items():
            v_build_deps = []
            if crate["has_build_script"]:
                cargo_build_script(
                    name = variant_name + "_build_script",
                    srcs = ["build.rs"],
                    build_script_env = {"CLAX_BUILD_COMMIT": "unknown"} | spec.get("build_script_env", build_script_env),
                    data = spec.get("build_script_data", build_script_data),
                    edition = crate["edition"],
                    deps = all_crate_deps(build = True),
                    proc_macro_deps = all_crate_deps(build_proc_macro = True),
                    rustc_flags = lint_flags + check_cfg,
                    version = crate["version"],
                )
                v_build_deps = [":" + variant_name + "_build_script"]
            v_deps = _resolve_deps(
                crate["deps"],
                deps_not_on,
                dep_overrides | spec.get("dep_overrides", {}),
                package,
                all_crate_deps(normal = True) + v_build_deps,
            )
            v_common = dict(common, rustc_flags = rustc_flags + spec.get("rustc_flags", []))
            rust_library(
                name = variant_name,
                srcs = srcs,
                compile_data = own_data + spec.get("compile_data", compile_data),
                crate_features = features,
                crate_name = lib,
                crate_root = crate["lib_root"],
                disable_pipelining = spec.get("disable_pipelining", disable_pipelining),
                proc_macro_deps = macros,
                visibility = spec.get("visibility", visibility),
                deps = v_deps,
                **v_common
            )
        if staticlib:
            rust_static_library(
                name = lib + "_static",
                srcs = srcs,
                compile_data = src_data,
                crate_features = features,
                crate_name = lib,
                crate_root = crate["lib_root"],
                proc_macro_deps = macros,
                visibility = visibility,
                deps = normal_deps,
                **common
            )
        if cdylib:
            rust_shared_library(
                name = lib + "_shared",
                srcs = srcs,
                compile_data = src_data,
                crate_features = features,
                crate_name = lib,
                crate_root = crate["lib_root"],
                proc_macro_deps = macros,
                visibility = visibility,
                deps = normal_deps,
                **common
            )
        if "wasm_deps" in crate:
            # The same sources for wasm32, with the dependencies Cargo
            # resolves for the Worker alone (MODULE.bazel's @crates_wasm).
            wasm = dict(
                common,
                aliases = {},
                compile_data = src_data,
                crate_features = features,
                crate_name = lib,
                crate_root = crate["lib_root"],
                proc_macro_deps = crate["wasm_proc_macro_deps"],
                srcs = srcs,
                target_compatible_with = ["@platforms//cpu:wasm32"],
                visibility = visibility,
                deps = [d + "_wasm" for d in crate["wasm_path_deps"]] + crate["wasm_deps"] + build_deps,
            )
            rust_library(name = lib + "_wasm", disable_pipelining = disable_pipelining, **wasm)
            if cdylib:
                rust_shared_library(name = lib + "_wasm_shared", **wasm)
        lib_test = lib + "_lib_test"
        lib_test_kwargs = test_kwargs(lib_test)
        groups = _lib_test_groups(split_lib_test.get("groups", []))
        if len(groups) > 1 and (lib_test in tests_use_clax or lib_test in tests_use_full_clax):
            fail("split_lib_test: %s runs the clax binary, whose path its shards' env cannot name" % lib_test)
        _test(
            name = lib_test,
            args = groups[0],
            crate = ":" + lib,
            proc_macro_deps = dev_macros,
            deps = unit_dev_deps,
            **lib_test_kwargs
        )
        runs = {"lib": ({}, [])} | {
            run: (spec.get("env", {}), spec.get("args", []))
            for run, spec in split_lib_test.get("reruns", {}).items()
        }
        for run, (env, args) in runs.items():
            for g, filters in enumerate(groups):
                if run == "lib" and g == 0:
                    continue
                native_test(
                    name = "%s_%s_test__%d" % (lib, run, g + 1),
                    src = ":" + lib_test,
                    out = "%s_%s_test__%d" % (lib, run, g + 1),
                    args = filters + args,
                    env = lib_test_kwargs["env"] | env,
                    timeout = "long",
                    tags = ["cpu:4"],
                )

    for bin, root in crate["bins"].items():
        rust_binary(
            name = bin,
            srcs = srcs,
            compile_data = src_data,
            crate_features = features,
            crate_root = root,
            proc_macro_deps = macros,
            visibility = visibility,
            deps = ([":" + lib] if lib else []) + normal_deps,
            **common
        )
        _test(
            name = bin + "_bin_test",
            srcs = srcs,
            crate_features = features,
            crate_name = bin.replace("-", "_"),
            crate_root = root,
            proc_macro_deps = macros + dev_macros,
            deps = ([":" + lib] if lib else []) + normal_deps + unit_dev_deps,
            **test_kwargs(bin + "_bin_test")
        )

    for variant_name, spec in bin_variants.items():
        bin_name = spec["bin"]
        if bin_name not in crate["bins"]:
            fail("bin_variants %s names %s, which is no binary of %s" % (variant_name, bin_name, package))
        root = crate["bins"][bin_name]
        v_deps = ([":" + lib] if lib else []) + _resolve_deps(
            crate["deps"],
            deps_not_on,
            dep_overrides | spec.get("dep_overrides", {}),
            package,
            all_crate_deps(normal = True) + build_deps,
        )
        rust_binary(
            name = variant_name,
            srcs = srcs,
            compile_data = src_data,
            crate_features = features,
            crate_name = bin_name.replace("-", "_"),
            crate_root = root,
            proc_macro_deps = macros,
            visibility = spec.get("visibility", visibility),
            deps = v_deps,
            **common
        )

    test_srcs = native.glob(["tests/**/*.rs"], allow_empty = True)
    roots = [r.split("/")[-1][:-len(".rs")] for r in crate["tests"].values()]
    for name, root in crate["tests"].items():
        if name in split_tests:
            stems = [f.split("/")[-1][:-len(".rs")] for f in native.glob(["tests/*.rs"], allow_empty = True)]
            stems += [f.split("/")[-2] for f in native.glob(["tests/*/mod.rs"], allow_empty = True)]
            spec = split_tests[name]
            modules = ["root"] + sorted([m for m in stems if m not in roots and m != "common"])
            dedicated = spec.get("dedicated", {})
            claimed = {}
            for suffix, dmods in dedicated.items():
                if not dmods:
                    fail("split_tests %s dedicated group %s is empty" % (name, suffix))
                for m in dmods:
                    if m not in modules:
                        fail("split_tests %s dedicated group %s names unknown module %s" % (name, suffix, m))
                    if m in claimed:
                        fail("split_tests %s module %s is in both dedicated groups %s and %s" % (name, m, claimed[m], suffix))
                    claimed[m] = suffix
            rest = [m for m in modules if m not in claimed]
            groups = spec["groups"]
            for g in range(groups):
                target_name = "%s__%d" % (name, g + 1)
                cfgs = ["--cfg", "clax_split"]
                for module in rest[g::groups]:
                    cfgs += ["--cfg", 'clax_split="%s"' % module]
                kwargs = test_kwargs(target_name, integration = True, uses_clax = name, base_name = name)
                kwargs["rustc_flags"] = rustc_flags + cfgs
                _test(
                    name = target_name,
                    srcs = test_srcs,
                    crate_features = features,
                    crate_name = name.replace("-", "_"),
                    crate_root = root,
                    proc_macro_deps = macros + dev_macros,
                    deps = ([":" + lib] if lib else []) + test_normal_deps + dev_deps,
                    **kwargs
                )
            for suffix, dmods in dedicated.items():
                target_name = "%s__%s" % (name, suffix)
                cfgs = ["--cfg", "clax_split"]
                for module in dmods:
                    cfgs += ["--cfg", 'clax_split="%s"' % module]
                kwargs = test_kwargs(target_name, integration = True, uses_clax = name, base_name = name)
                kwargs["rustc_flags"] = rustc_flags + cfgs
                _test(
                    name = target_name,
                    srcs = test_srcs,
                    crate_features = features,
                    crate_name = name.replace("-", "_"),
                    crate_root = root,
                    proc_macro_deps = macros + dev_macros,
                    deps = ([":" + lib] if lib else []) + test_normal_deps + dev_deps,
                    **kwargs
                )
            continue
        _test(
            name = name,
            srcs = test_srcs,
            crate_features = features,
            crate_name = name.replace("-", "_"),
            crate_root = root,
            proc_macro_deps = macros + dev_macros,
            deps = ([":" + lib] if lib else []) + test_normal_deps + dev_deps,
            **test_kwargs(name, integration = True)
        )

def _resolve_deps(crate_deps, deps_not_on, overrides, package, extra_deps):
    """Applies `dep_overrides` and `deps_not_on` to `crate_deps`."""
    for dep in overrides:
        if dep not in crate_deps:
            fail("dep_overrides names %s, which is no dependency of %s" % (dep, package))
    deps = [overrides.get(d, d) for d in crate_deps if d not in deps_not_on] + extra_deps
    for dep, platforms in deps_not_on.items():
        if dep not in crate_deps:
            fail("deps_not_on names %s, which is no dependency of %s" % (dep, package))
        target = overrides.get(dep, dep)
        deps = deps + select(
            {p: [] for p in platforms} | {"//conditions:default": [target]},
        )
    return deps

def _lib_test_groups(groups):
    """libtest's arguments for each share of a package's unit tests, the
    rest first (split_lib_test in cargo_package)."""
    rest = [a for group in groups for f in group for a in ("--skip", f)]
    return [rest] + [
        group + [a for earlier in groups[:g] for f in earlier for a in ("--skip", f)]
        for g, group in enumerate(groups)
    ]

def _uniq(labels):
    """`labels` without repeats, in order: a label may be both a crate's
    compile data and its tests'."""
    return [x for i, x in enumerate(labels) if x not in labels[:i]]

def _test(name, **kwargs):
    """A rust_test with this workspace's defaults."""
    rust_test(
        name = name,
        # Bazel's default is five minutes; a loaded developer machine needs
        # more for the largest suites. CI sets its own (.bazelrc, ci).
        timeout = "long",
        # libtest runs four tests at a time (RUST_TEST_THREADS, .bazelrc):
        # Bazel books the four cores, as the browser tests book their eight.
        tags = ["cpu:4"],
        **kwargs
    )
