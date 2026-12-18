#!/usr/bin/env python3
"""Prints each use in product code of a store writer kept for tests, and
fails if there is any.

    scripts/check-access-writers.py FILE...

Every Rust source of each FILE's crate (the nearest directory above it
with a Cargo.toml) is read too, for its `mod` declarations, so that a
FILE declared as a `#[cfg(test)] mod` elsewhere counts as test code.
scripts/check-access-writers.sh, which lists the files, describes the
contract.
"""

import glob
import os
import re
import sys

# The store writers that change a clax's access rows without asking its
# access store: tests set rows up with them; product code changes access
# through clax_http::access_host::change_access and the `*_answered` /
# `*_pending` writers. A new writer that skips the access store is added
# here.
WRITERS = (
    "share_artifact_for_test",
    "set_general_access_for_test",
    "set_site_open_to_world_for_test",
    "set_link_access_for_test",
)
USE = re.compile(r"\b(" + "|".join(WRITERS) + r")\b")
DEFINITION = re.compile(r"\bfn\s+$")
DEFINED = re.compile(r"\bfn\s+(?:" + "|".join(WRITERS) + r")\b")
TEST_SUPPORT = ("clax-testkit", "clax-fake-exe")
CFG = re.compile(r"#(!?)\[\s*cfg\s*\(")
MOD_DECL = re.compile(r"\bmod\s+(r#)?(\w+)\s*;")
PATH_ATTR = re.compile(r'#\[\s*path\s*=\s*"([^"]*)"\s*\]')


def blank(text):
    """TEXT with every comment and the inside of every string and char
    literal turned into spaces (newlines kept), so that offsets, lines and
    brackets of the code stay where they were. The quotes of a string stay;
    a `#[path = "…"]` attribute's string is kept whole."""
    out = list(text)
    n = len(text)
    i = 0

    def clear(a, b):
        for k in range(a, b):
            if out[k] != "\n":
                out[k] = " "

    while i < n:
        c = text[i]
        if text.startswith("//", i):
            j = text.find("\n", i)
            j = n if j < 0 else j
            clear(i, j)
            i = j
        elif text.startswith("/*", i):
            depth, j = 1, i + 2
            while j < n and depth:
                if text.startswith("/*", j):
                    depth, j = depth + 1, j + 2
                elif text.startswith("*/", j):
                    depth, j = depth - 1, j + 2
                else:
                    j += 1
            clear(i, j)
            i = j
        elif c in "rb" and re.match(r"(?:br|r)#*\"", text[i:i + 260]) and (
            i == 0 or not (text[i - 1].isalnum() or text[i - 1] == "_")
        ):
            m = re.match(r"(?:br|r)(#*)\"", text[i:])
            close = '"' + m.group(1)
            start = i + m.end()
            j = text.find(close, start)
            j = n if j < 0 else j
            clear(start, j)
            i = j + len(close)
        elif c == '"':
            j = i + 1
            while j < n and text[j] != '"':
                j += 2 if text[j] == "\\" else 1
            if not re.search(r"#\[\s*path\s*=\s*$", text[max(0, i - 40):i]):
                clear(i + 1, j)
            i = j + 1
        elif c == "'":
            # A char literal ('a', '\n', '\u{1F600}', b'x'), not a lifetime.
            m = re.match(r"'(?:\\(?:u\{[0-9a-fA-F]+\}|x[0-9a-fA-F]{2}|.)|[^\\'\n])'", text[i:])
            if m:
                clear(i + 1, i + m.end() - 1)
                i += m.end()
            else:
                i += 1
        else:
            i += 1
    return "".join(out)


def matching(code, i, open_, close):
    """The index just past the bracket that closes the one at I."""
    depth = 0
    for j in range(i, len(code)):
        if code[j] == open_:
            depth += 1
        elif code[j] == close:
            depth -= 1
            if depth == 0:
                return j + 1
    return len(code)


def is_test_cfg(pred):
    """Whether a cfg predicate holds only under test: `test`, or an `all(…)`
    with `test` among its arguments."""
    pred = pred.strip()
    if pred == "test":
        return True
    m = re.match(r"all\s*\((.*)\)$", pred, re.S)
    if not m:
        return False
    args, depth, cur = [], 0, ""
    for ch in m.group(1):
        if ch == "," and depth == 0:
            args.append(cur)
            cur = ""
            continue
        depth += ch == "("
        depth -= ch == ")"
        cur += ch
    args.append(cur)
    return any(is_test_cfg(a) for a in args)


def item_end(code, i):
    """From I, just past a run of outer attributes, the index just past the
    item that follows: its `;`, or the `}` that closes its first `{`."""
    n = len(code)
    depth = 0
    j = i
    while j < n:
        c = code[j]
        if c == "#" and depth == 0 and code[j + 1:j + 2] == "[":
            j = matching(code, j + 1, "[", "]")
            continue
        if c in "([":
            depth += 1
        elif c in ")]":
            depth -= 1
        elif depth == 0 and c == ";":
            return j + 1
        elif depth == 0 and c == "{":
            return matching(code, j, "{", "}")
        j += 1
    return n


def test_spans(code):
    """The (start, end) offsets of the code under `#[cfg(test)]`, and
    whether the whole file is (an inner `#![cfg(test)]`)."""
    spans = []
    whole = False
    for m in CFG.finditer(code):
        open_ = m.end() - 1
        close = matching(code, open_, "(", ")")
        if not is_test_cfg(code[open_ + 1:close - 1]):
            continue
        if m.group(1):
            whole = True
            continue
        attr_end = matching(code, m.start() + 1 + len(m.group(1)), "[", "]")
        spans.append((m.start(), item_end(code, attr_end)))
    return spans, whole


def declared_files(path, code, spans_only):
    """The files that PATH's `mod name;` declarations name; with
    SPANS_ONLY, only those under `#[cfg(test)]`."""
    spans, whole = test_spans(code)
    here = os.path.dirname(os.path.abspath(path))
    stem = os.path.splitext(os.path.basename(path))[0]
    found = []
    for m in MOD_DECL.finditer(code):
        if spans_only and not whole and not any(a <= m.start() < b for a, b in spans):
            continue
        # The attributes directly before the declaration.
        k = m.start()
        while k > 0 and code[k - 1] in " \t\n":
            k -= 1
        attrs = ""
        while k > 0 and code[k - 1] == "]":
            a = code.rfind("#[", 0, k)
            if a < 0:
                break
            attrs = code[a:k] + attrs
            k = a
            while k > 0 and code[k - 1] in " \t\n":
                k -= 1
        p = PATH_ATTR.search(attrs)
        name = m.group(2)
        if p:
            found.append(os.path.abspath(os.path.join(here, p.group(1))))
            continue
        dirs = [here] if stem in ("lib", "main", "mod") else [os.path.join(here, stem), here]
        for d in dirs:
            for c in (os.path.join(d, name + ".rs"), os.path.join(d, name, "mod.rs")):
                found.append(os.path.abspath(c))
    return found


def in_test_dir(path):
    """Whether PATH is under a crate's tests/ or benches/ directory, or in
    a test support crate."""
    parts = os.path.normpath(os.path.abspath(path)).split(os.sep)
    if any(p in TEST_SUPPORT for p in parts):
        return True
    for k, p in enumerate(parts[:-1]):
        if p in ("tests", "benches") and os.path.exists(os.sep.join(parts[:k] + ["Cargo.toml"])):
            return True
    return False


def crate_of(path):
    """The directory of the crate PATH is in, or None."""
    d = os.path.dirname(os.path.abspath(path))
    while True:
        if os.path.exists(os.path.join(d, "Cargo.toml")):
            return d
        up = os.path.dirname(d)
        if up == d:
            return None
        d = up


def read(path):
    with open(path, encoding="utf-8") as f:
        return f.read()


def main(argv):
    checked = argv
    codes = {}
    for p in checked:
        codes[os.path.abspath(p)] = blank(read(p))
    for crate in sorted({c for c in map(crate_of, checked) if c}):
        for p in glob.glob(os.path.join(crate, "**", "*.rs"), recursive=True):
            if os.path.abspath(p) not in codes and "/target/" not in p and "/node_modules/" not in p:
                codes[os.path.abspath(p)] = blank(read(p))
    # Files that are the body of a #[cfg(test)] mod, and every file
    # declared from inside one, transitively.
    test_files = set()
    frontier = []
    for p, code in codes.items():
        frontier += declared_files(p, code, True)
    while frontier:
        f = frontier.pop()
        if f in test_files:
            continue
        test_files.add(f)
        if f in codes:
            frontier += declared_files(f, codes[f], False)
        elif os.path.exists(f):
            codes[f] = blank(read(f))
            frontier += declared_files(f, codes[f], False)
    found = []
    for p in checked:
        key = os.path.abspath(p)
        if key in test_files or in_test_dir(p):
            continue
        code = codes[key]
        spans, whole = test_spans(code)
        if whole:
            continue
        # A writer's own body may use another writer.
        for d in DEFINED.finditer(code):
            spans.append((d.start(), item_end(code, d.end())))
        for m in USE.finditer(code):
            if any(a <= m.start() < b for a, b in spans):
                continue
            if DEFINITION.search(code[max(0, m.start() - 20):m.start()]):
                continue
            line = code.count("\n", 0, m.start()) + 1
            found.append(f"{p}:{line}: {m.group(1)} in product code")
    for f in found:
        print(f)
    if found:
        print(
            f"{len(found)} use(s) of a store writer kept for tests in product code: "
            "change a clax's access through clax_http::access_host::change_access "
            "(scripts/check-access-writers.sh)",
            file=sys.stderr,
        )
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
