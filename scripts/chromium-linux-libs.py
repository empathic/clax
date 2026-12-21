#!/usr/bin/env python3
"""The shared libraries and fonts the Linux Chromium runs with, pinned.

    scripts/chromium-linux-libs.py > bazel/playwright/linux_libs.bzl

Resolves ROOTS through their Depends and Pre-Depends in Ubuntu 22.04's
amd64 archive, as one dated snapshot (snapshot.ubuntu.com keeps every
snapshot for good) records it, and prints each package of the closure with
its version, address and SHA-256. bazel/playwright/repo.bzl unpacks them
beside the Linux Chromium, and the browser runs with them in place of the
machine's: the browser tests render alike on a remote worker and in CI.

To update: set SNAPSHOT to a later date (the newest day Ubuntu published),
run the line above, and commit the result. To add a library, add the
package that ships it to ROOTS. EXCLUDE is what still comes from the
machine: glibc, which has to match the machine's own dynamic loader, and
packages that carry no library the browser loads (maintainer-script tools).
"""

import json
import lzma
import re
import sys
import urllib.request

SNAPSHOT = "20261201T000000Z"
ARCHIVE = "https://snapshot.ubuntu.com/ubuntu/" + SNAPSHOT
SUITES = ["jammy", "jammy-updates", "jammy-security"]
COMPONENTS = ["main", "universe"]

# What `ldd` lists for chrome and chrome-headless-shell (Chrome for Testing,
# linux64), by the package that ships it, and the fonts.
ROOTS = [
    "libasound2",
    "libatk-bridge2.0-0",
    "libatk1.0-0",
    "libatspi2.0-0",
    "libcairo2",
    "libcups2",
    "libdbus-1-3",
    "libdrm2",
    "libgcc-s1",
    "libexpat1",
    "libgbm1",
    "libglib2.0-0",
    "libnspr4",
    "libnss3",
    "libpango-1.0-0",
    "libudev1",
    "libx11-6",
    "libxcb1",
    "libxcomposite1",
    "libxdamage1",
    "libxext6",
    "libxfixes3",
    "libxkbcommon0",
    "libxrandr2",
    "libfontconfig1",
    "libfreetype6",
    "fonts-dejavu-core",
    "fonts-liberation",
]

EXCLUDE = {
    # glibc: libc, libm, libdl, libpthread, librt and the loader itself.
    "libc6",
    # Maintainer-script tools and configuration, no library.
    "adduser",
    "debconf",
    "debconf-2.0",
    "dpkg",
    "init-system-helpers",
    "lsb-base",
    "perl-base",
    "sensible-utils",
    "ucf",
}


def version_key(v):
    """dpkg's ordering of version strings, as a sort key."""

    def part(s):
        out = []
        while s:
            m = re.match(r"^([^0-9]*)([0-9]*)", s)
            text, num = m.group(1), m.group(2)
            out.append(tuple((0 if c == "~" else 1 if not c else 2 if c.isalpha() else 3, ord(c)) for c in text) + ((1, 0),))
            out.append(int(num or 0))
            s = s[m.end():]
        return out

    epoch, _, rest = v.rpartition(":") if ":" in v else ("0", "", v)
    upstream, _, revision = rest.rpartition("-") if "-" in rest else (rest, "", "0")
    return (int(epoch or 0), part(upstream), part(revision))


def stanzas(text):
    for block in text.split("\n\n"):
        fields, key = {}, None
        for line in block.splitlines():
            if line[:1] in (" ", "\t") and key:
                fields[key] += "\n" + line.strip()
            elif ":" in line:
                key, _, value = line.partition(":")
                fields[key] = value.strip()
        if "Package" in fields:
            yield fields


def index():
    best, provides = {}, {}
    for suite in SUITES:
        for component in COMPONENTS:
            url = "%s/dists/%s/%s/binary-amd64/Packages.xz" % (ARCHIVE, suite, component)
            with urllib.request.urlopen(url) as r:
                text = lzma.decompress(r.read()).decode()
            for p in stanzas(text):
                name = p["Package"]
                if name not in best or version_key(p["Version"]) > version_key(best[name]["Version"]):
                    best[name] = p
                for v in p.get("Provides", "").split(","):
                    v = v.strip().split(" ")[0]
                    if v:
                        provides.setdefault(v, set()).add(name)
    return best, provides


def closure(best, provides):
    seen, todo = set(), list(ROOTS)
    while todo:
        name = todo.pop()
        if name in EXCLUDE or name in seen:
            continue
        if name not in best:
            candidates = sorted(provides.get(name, ()))
            if not candidates:
                sys.exit("no package is or provides %s" % name)
            if any(c in seen for c in candidates):
                continue
            name = candidates[0]
            if name in EXCLUDE or name in seen:
                continue
        seen.add(name)
        p = best[name]
        for field in ("Pre-Depends", "Depends"):
            for dep in filter(None, (d.strip() for d in p.get(field, "").split(","))):
                alternatives = [a.strip().split(" ")[0].split(":")[0] for a in dep.split("|")]
                if any(a in seen for a in alternatives):
                    continue
                todo.append(next((a for a in alternatives if a in best), alternatives[0]))
    return sorted(seen)


def main():
    best, provides = index()
    packages = [
        {
            "package": name,
            "sha256": best[name]["SHA256"],
            "url": "%s/%s" % (ARCHIVE, best[name]["Filename"]),
            "version": best[name]["Version"],
        }
        for name in closure(best, provides)
    ]
    sys.stdout.write("\n".join([
        '"""The Ubuntu 22.04 amd64 packages the Linux Chromium runs with.',
        "",
        "Generated by scripts/chromium-linux-libs.py from the snapshot it names:",
        "its roots and their dependency closure, less glibc. Do not edit.",
        '"""',
        "",
        "SNAPSHOT = " + json.dumps(SNAPSHOT),
        "",
        "LINUX_X64_PACKAGES = " + json.dumps(packages, indent=4, sort_keys=True),
    ]) + "\n")


if __name__ == "__main__":
    main()
