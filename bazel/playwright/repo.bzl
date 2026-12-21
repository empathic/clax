"""The Chromium the browser tests run, pinned by checksum.

`@chromium//:browsers` is a directory laid out as PLAYWRIGHT_BROWSERS_PATH
expects for the locked @playwright/test: Chromium, Chromium headless shell
and Playwright's ffmpeg (which `recordVideo` encodes with) from
browsers.bzl, which scripts/bazel-sync.sh derives from web/pnpm-lock.yaml.
It is chosen by the platform the tests are built for, not the machine
running Bazel: a Mac building for the remote Linux workers
(`--config=remote-linux`) hands them Linux's. Each system's builds are a
repository of their own (`chromium_linux_x64`, ...), fetched only when a
build selects it. Nothing is downloaded while a test runs.
"""

load(":browsers.bzl", "BROWSERS")

# Each key of BROWSERS, as the platform constraints that select it.
_CONSTRAINTS = {
    "linux-arm64": ["@platforms//os:linux", "@platforms//cpu:aarch64"],
    "linux-x64": ["@platforms//os:linux", "@platforms//cpu:x86_64"],
    "mac-arm64": ["@platforms//os:macos", "@platforms//cpu:aarch64"],
    "mac-x64": ["@platforms//os:macos", "@platforms//cpu:x86_64"],
}

def _repo_name(key):
    return "chromium_" + key.replace("-", "_")

def _chromium_impl(rctx):
    for archive in BROWSERS[rctx.attr.system]:
        rctx.download_and_extract(
            url = archive["url"],
            sha256 = archive["sha256"],
            output = "browsers/" + archive["dir"],
        )
        # What Playwright's installer writes when an install is complete.
        rctx.file("browsers/%s/INSTALLATION_COMPLETE" % archive["dir"], "")
        rctx.file("browsers/%s/DEPENDENCIES_VALIDATED" % archive["dir"], "")
    rctx.file("BUILD.bazel", """\
# The browsers directory, as one target (PLAYWRIGHT_BROWSERS_PATH).
exports_files(["browsers"], visibility = ["//visibility:public"])
""")

chromium_repository = repository_rule(
    implementation = _chromium_impl,
    attrs = {"system": attr.string(mandatory = True, values = BROWSERS.keys())},
    doc = "One system's pinned Chromium builds for the locked Playwright.",
)

def _chromium_hub_impl(rctx):
    lines = ["# The browsers for the platform the build targets."]
    branches = []
    for key in sorted(BROWSERS.keys()):
        lines.append("config_setting(name = %r, constraint_values = %r)" % (key, _CONSTRAINTS[key]))
        branches.append("        %r: \"@%s//:browsers\"," % (":" + key, _repo_name(key)))
    lines.append("""\
alias(
    name = "browsers",
    actual = select(
        {{
{branches}
        }},
        no_match_error = "no pinned Chromium for this target platform (bazel/playwright/browsers.bzl)",
    ),
    visibility = ["//visibility:public"],
)""".format(branches = "\n".join(branches)))
    rctx.file("BUILD.bazel", "\n".join(lines) + "\n")

chromium_hub = repository_rule(
    implementation = _chromium_hub_impl,
    doc = "`@chromium//:browsers`: the target platform's pinned Chromium.",
)

def _playwright_impl(_mctx):
    for key in BROWSERS.keys():
        chromium_repository(name = _repo_name(key), system = key)
    chromium_hub(name = "chromium")

playwright = module_extension(
    implementation = _playwright_impl,
    doc = "The pinned Chromium (repository `chromium`), one repository per system.",
)
