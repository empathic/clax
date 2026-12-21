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

On Linux x86_64 the browsers run with pinned libraries and fonts, never the
machine's: the Ubuntu 22.04 packages linux_libs.bzl names
(scripts/chromium-linux-libs.py) are unpacked into `browsers/linux-libs`,
and each browser executable is replaced by a script that puts their
libraries first on LD_LIBRARY_PATH, points fontconfig at their fonts
(`fonts.conf`) and runs the real executable. Only that browser and the
processes it starts see them; node and clax do not. What still comes from
the machine: glibc (libc, libm, libdl, libpthread, librt and the dynamic
loader, which must be the machine's own) and /bin/sh, which runs the
script.
"""

load(":browsers.bzl", "BROWSERS")
load(":linux_libs.bzl", "LINUX_X64_PACKAGES")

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
    if rctx.attr.system == "linux-x64":
        _pin_linux_libs(rctx)
    rctx.file("BUILD.bazel", """\
# The browsers directory, as one target (PLAYWRIGHT_BROWSERS_PATH).
exports_files(["browsers"], visibility = ["//visibility:public"])
""")

_LIBS = "browsers/linux-libs"

# Where the packages put what the browser loads, relative to _LIBS.
_LIB_DIRS = ["usr/lib/x86_64-linux-gnu", "usr/lib/x86_64-linux-gnu/nss", "lib/x86_64-linux-gnu"]

# The executable Playwright launches in each browser's directory.
_LINUX_X64_EXECUTABLES = {
    "chromium-": "chrome-linux64/chrome",
    "chromium_headless_shell-": "chrome-headless-shell-linux64/chrome-headless-shell",
}

_FONTS_CONF = """\
<?xml version="1.0"?>
<!DOCTYPE fontconfig SYSTEM "urn:fontconfig:fonts.dtd">
<!-- The browser tests' fonts, and no others (bazel/playwright/repo.bzl). -->
<fontconfig>
  <dir prefix="relative">usr/share/fonts</dir>
  <cachedir prefix="xdg">fontconfig</cachedir>
  <alias><family>sans-serif</family><prefer><family>DejaVu Sans</family></prefer></alias>
  <alias><family>serif</family><prefer><family>DejaVu Serif</family></prefer></alias>
  <alias><family>monospace</family><prefer><family>DejaVu Sans Mono</family></prefer></alias>
  <alias><family>system-ui</family><prefer><family>DejaVu Sans</family></prefer></alias>
  <alias><family>Arial</family><prefer><family>Liberation Sans</family></prefer></alias>
  <alias><family>Helvetica</family><prefer><family>Liberation Sans</family></prefer></alias>
  <alias><family>Times New Roman</family><prefer><family>Liberation Serif</family></prefer></alias>
  <alias><family>Courier New</family><prefer><family>Liberation Mono</family></prefer></alias>
</fontconfig>
"""

def _pin_linux_libs(rctx):
    for pkg in LINUX_X64_PACKAGES:
        deb = "debs/%s.deb" % pkg["package"]
        rctx.download(url = pkg["url"], sha256 = pkg["sha256"], output = deb)
        unpacked = "debs/" + pkg["package"]
        rctx.extract(deb, output = unpacked)
        data = [unpacked + "/data.tar." + ext for ext in ("zst", "xz", "gz")]
        data = [d for d in data if rctx.path(d).exists]
        if not data:
            fail("no data archive in %s" % pkg["url"])
        rctx.extract(data[0], output = _LIBS)
    rctx.delete("debs")

    # What the browser never reads, some of it symlinks out of the tree.
    for unused in ["usr/share/doc", "usr/share/man", "usr/share/lintian", "usr/share/bug", "usr/share/bash-completion", "usr/bin", "usr/sbin", "bin", "sbin", "etc", "var"]:
        rctx.delete("%s/%s" % (_LIBS, unused))
    rctx.file(_LIBS + "/fonts.conf", _FONTS_CONF)

    executables = [
        archive["dir"] + "/" + exe
        for archive in BROWSERS["linux-x64"]
        for prefix, exe in _LINUX_X64_EXECUTABLES.items()
        if archive["dir"].startswith(prefix)
    ]
    for exe in executables:
        path = "browsers/" + exe
        depth = len(exe.split("/")) - 1
        up = "/".join([".."] * depth)
        moved = rctx.execute(["mv", path, path + ".real"])
        if moved.return_code:
            fail("could not move %s aside: %s" % (path, moved.stderr))
        rctx.file(path, """\
#!/bin/sh
# Runs the browser with the pinned libraries and fonts (bazel/playwright/repo.bzl).
here="$(cd "$(dirname "$0")" && pwd)"
libs="$here/{up}/linux-libs"
LD_LIBRARY_PATH="{dirs}"
FONTCONFIG_FILE="$libs/fonts.conf"
# Fontconfig's cache, under the test's own scratch directory.
XDG_CACHE_HOME="${{XDG_CACHE_HOME:-${{TEST_TMPDIR:-${{TMPDIR:-/tmp}}}}}}"
export LD_LIBRARY_PATH FONTCONFIG_FILE XDG_CACHE_HOME
exec "$here/{name}.real" "$@"
""".format(
            up = up,
            dirs = ":".join(["$libs/" + d for d in _LIB_DIRS]),
            name = exe.split("/")[-1],
        ), executable = True)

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
