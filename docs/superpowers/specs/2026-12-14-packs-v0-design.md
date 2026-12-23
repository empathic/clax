# Packs v0: organizing a clax's code

The Pack API reference is `2026-12-14-packs-v0/pack-api.md`. This note
says what packs are for and why the format is as it is.

## What a pack is for

A clax's page grows: its own JavaScript reads and writes the clax's
documents, and the rules it keeps (a column's limit, who may move a card)
end up spread through the page. A pack gives the implementer of a clax
(the coding agent or person building it) a place for one piece of that
code, with:

- a **name** and **typed operations** (`surface.d.ts`): what the rest of
  the clax may ask of the piece;
- a **boundary** (`pack.json`'s `needs`): the collections it reads and
  writes, and the operations of other packs it calls;
- its **code** (`lib.js` and the modules it imports), which runs in the
  viewer's browser when the page calls `clax.pack(name)`.

A pack is part of the clax's source. It needs no approval, every viewer
of the page gets it, and publishing a version is all that puts it to use.
Clax checks every pack of a version before recording the version, on a
native daemon and on the hosted Worker alike, and `clax pack check` makes
the same checks on a directory.

## Imports within, calls across

Decided by Alex Kesling (owner), 2026-12-14.

- A pack may hold several `.js` files. They import each other with
  relative ES imports, and every import resolves inside the pack's own
  directory. An import that leaves the pack, a bare specifier, a URL,
  `import()` and `import.meta` are refused, each with its own code.
- `lib.js` is the entry: its exports are the pack's operations.
- Another pack is reached only through declared, checked calls:
  `needs.packs` names its operations, and the library calls
  `clax.<pack>.<op>()`. A pack never imports another pack's code, so each
  keeps its own `needs.db` boundary: a call across runs the other pack's
  code with that pack's `clax`, checked against that pack's surface.
- The pack hash covers every file of the pack.

## How the modules run

The page runs a pack as one module the site makes of its files (the
reference's section 6.1): every module other than `lib.js` is a function
called once, in ECMAScript's order, before `lib.js`'s code, and an import
is a `const` binding of the value its module exported. This keeps what the
single-file design had:

- **One text, one address.** The page loads one module per pack, at an
  address naming its text's SHA-256; a pack of `lib.js` alone gives the
  same text it always did.
- **Each call its own `clax`.** The module is one function of `clax`, run
  afresh for every call, so every module of the pack sees the call's own
  `clax` and nothing of another call's.
- **Lines point into the right file.** Each module keeps its lines, and
  the descriptor says where each module starts, so the runtime names
  `packs/<pack>/<path>:<line>` for an error a library throws; the
  validator names the module and line of every refusal.

What it gives up, and why that is acceptable here:

- **No cycles.** A module runs after every module it imports, so modules
  that import each other in a cycle are refused rather than evaluated in a
  partial state.
- **Exports are values, not live bindings.** An import reads its module's
  exports once that module's top level ran. So a module exports `const`,
  `function` and `class` declarations, never `let` or `var`, and a binding
  that changed later would not be seen.
- **No default exports and no re-exports.** A module's exports are its own
  named declarations: what a reader finds by its name in that file.

## Limits

At most 32 modules a pack, together at most what one file of a version
may be (16 MiB), since the page loads them as one module. Depth has no
bound of its own: a chain of imports passes through each module once, and
nothing recurses per level when the modules run. A module `lib.js` does
not reach is refused, so every file of a pack is code that runs. A chain
of calls across packs passes through at most four packs.
