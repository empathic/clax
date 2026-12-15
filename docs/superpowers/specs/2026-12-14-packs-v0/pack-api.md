# Pack API 1.0: reference

Status: what Clax builds. The format and its checks are `crates/clax-pack`
and `clax pack check`; a publish runs the same checks
(`crates/clax-server/src/packs.rs`), on a native daemon and on the hosted
Worker; the library runtime is the page's (`web/bridge/src/pack/`), which
`clax.pack(name)` of the root contract `clax@1.1` runs. Where this text
and the code differ, the code is what Clax does. The design note beside
this file, `../2026-12-14-packs-v0-design.md`, says why the format is as
it is.

Terms. A *clax* is a page Clax hosts (plural *claxen*). A *pack* is one
directory of a clax holding one piece of its code: a manifest, a surface
and a library. The *implementer* of a clax (the coding agent or person
who builds it) uses packs to organize its code: each pack a piece with a
name, typed operations, the documents it may reach and the other packs it
calls. A pack's *library* is its JavaScript: `lib.js`, whose exports are
the pack's operations, and the modules it imports. A *surface* is a set
of typed operations written in the `.d.ts` notation of
`crates/clax-surface/src/lib.rs` ("The `.d.ts` notation"), as section 4
gives it. An *operation's dotted name* is the surface's name, then its
namespaces and its own name, joined by `.` (`board.columns.list`); its
*name below the surface* leaves the surface's name out (`columns.list`).

Two rules shape a pack's code:

- **Imports within.** A pack's modules import each other with relative
  ES imports (`import { live } from "./docs.js"`); every import resolves
  inside the pack's own directory.
- **Calls across.** Another pack is reached only through declared,
  checked calls: `needs.packs` names its operations, and the library calls
  them as `clax.<pack>.<op>(…)`. A pack never imports another pack's code,
  so each keeps its own `needs.db` boundary.

The *environment* is the Clax instance's settings. The sizes and counts
that bound a pack (1.4) are the members of `clax_pack::Settings`, which a
check is given; every Clax today gives it `Settings::default()`, and no
instance setting changes them.

Throughout, "refused with `code`" names the stable code of section 9.

---

## 1. The directory layout

### 1.1 Where packs live

A clax lists its packs once, in `clax.json`, and each pack is the directory
`packs/<name>/` of the clax:

```json
{"contract": "clax@1.1", "capabilities": {"db": {}}, "packs": ["board"]}
```

`packs` is an array of pack names, each once. Every name listed has a
directory `packs/<name>/`, and every directory directly under `packs/` is
listed. A directory that holds no file, at any depth, is not part of a
clax's packs (a publish carries files, not directories; section 8 says the
same of the hash): a listed pack whose directory holds no file has none
(`missing_pack`), and an empty directory is neither refused nor listed. A
publish checks a clax's packs only when `packs` lists one: a clax whose
`clax.json` lists none (no `packs`, or an empty one) has no packs, and
its `packs/` directory, if any, is its page's own files. `clax pack check`,
asked of a directory, checks it as written. The other members of
`clax.json` are not part of the Pack API, but `clax.json` must be one a
publish takes (`clax_core::manifest::parse` and the capabilities'
validator), or the check refuses it (A1). A page that calls
`clax.pack(name)` declares `"contract": "clax@1.1"` (section 7).

### 1.2 Inside a pack

```text
packs/<pack>/
  pack.json              fixed name, required: the manifest (section 2)
  surface.d.ts           fixed name, required: the operations (section 4)
  lib.js                 fixed name; required exactly when the surface has an operation (5.1)
  <path>.js              any other module, at any depth: what lib.js imports (5.2)
```

- **Modules.** Every file whose name ends in `.js` is one of the pack's
  modules (section 5): `lib.js` at the pack's root, and any other, at the
  root (`docs.js`) or in a directory (`rules/wip.js`). A module `lib.js`
  does not import, directly or through others, is refused
  (`unused_module`).
- **Nothing else.** A file at any place other than `pack.json`,
  `surface.d.ts` and the modules, and any file or directory whose name
  starts with `.`, is refused (`unexpected_file`). A pack holds regular
  files only: a symbolic link or any other file that is not a regular
  file is refused (`unexpected_file`), not followed, and its pack has no
  hash. A directory that holds no file is not part of the pack.
- **Paths.** Every segment of every path in a pack is made of ASCII
  letters, digits, `_`, `-` and `.`, does not start with `.`, and is at
  most 64 bytes (`clax_pack::text::NAME_BYTES`); a path has at most 8
  segments below the pack's directory (`clax_pack::text::PATH_SEGMENTS`).
  Anything else is refused (`unexpected_file`).
- **Fix `pack.json` and the surface first.** A pack whose `pack.json` or
  `surface.d.ts` is refused has its modules read (5.4) and their imports
  followed (5.3), but `lib.js`'s exports are not checked against the
  surface (E9, E10) until the surface reads.
- **Text.** Every file of a pack is UTF-8 text with no byte-order mark, no
  carriage return (U+000D), no control character other than tab (U+0009) and
  line feed (U+000A) (`not_text`), and no character that shows nothing or
  changes the direction of text, as `clax_surface::hidden` decides
  (`crates/clax-surface/src/lib.rs`, "The checks", the table of code points),
  and no line separator or paragraph separator (U+2028, U+2029), at which
  JavaScript ends a line though an editor may show it going on, so that a
  `//` comment would end there and the code after it run
  (`hidden_character`). This holds for the modules and the JSON as much as
  for the surface: what a library runs is what a reviewer sees.

### 1.3 Names

A pack's name is one lowercase word, `^[a-z][a-z0-9]*$`, at most 64 bytes
(`invalid_name` in `clax.json`). It equals the surface's name (`declare
const <name>`, `name_mismatch`). It is not a reserved name
(`reserved_name`): `clax`, `core`, `rules`, a top-level namespace of
Clax's own surface (`artifact`, `artifacts`, `files`, `draft`, `db`,
`threads`, `web`, and the others `clax_surface::Reserved::of` computes,
`crates/clax-surface/src/check.rs`), a field name `STEP_FIELDS` lists
there, or a JavaScript reserved or strict-mode word. These are the surface
crate's own rules for a host's surface name (`Reserved::refuses`),
applied to the directory.

A module's path keeps the path rules of 1.2 and ends in `.js`; nothing
else bounds its name.

### 1.4 Settings that bound a pack

The members of `clax_pack::Settings` (`crates/clax-pack/src/settings.rs`).
A Clax uses `Settings::default()`; no instance setting changes them.

| Bound | `Settings` member, and its default | Refusal |
|---|---|---|
| Packs in one clax | `packs`: 7 (`clax_pack::PACKS`) | `too_many_packs` |
| `pack.json`, and each module | No member: what any file of a version is held to, 16 MiB (`clax_core::publish::MAX_FILE_BYTES`) | `too_large` |
| `surface.d.ts` | `surface_bytes`: 64 KiB, `clax_surface::Limits::file_bytes` | `too_large` |
| Modules in one pack | `modules`: 32 (`clax_pack::MODULES`) | `too_many_modules` |
| A pack's modules together | `library_bytes`: 16 MiB, what one file of a version is held to, since the page loads them as one module (6.1) | `too_large` |
| Patterns in `needs.db.read`, and in `needs.db.write` | `patterns`, each: 64, the rules of a clax's documents (`clax_core::db::MAX_RULES`) | `too_large` |
| Refusals one check reports | `refusals`: 64, `clax_surface::Limits::manifest_errors` | (the report says how many files' refusals it leaves out) |
| How deep the arrays and objects of a JSON file of a pack nest | `json_nesting`: 128, `clax_surface::Limits::value_depth` | `invalid_json` |

Two bounds are not settings: a chain of calls between packs passes
through at most 4 packs (`clax_pack::MAX_CHAIN`, 6.6), and a module's
parse runs on a stack sized from its text (5.4).

---

## 2. `pack.json`

The manifest. It says which version of the Pack API the pack is written
against and what the library may reach: the clax's documents, and other
packs. It has no name and no description: the pack's name is its
directory's (and the surface's), its description the doc comment of the
surface's `declare const`.

### 2.1 Fields

| Field | Type | Required | Left out, it means | Rules |
|---|---|---|---|---|
| `clax_pack` | string | yes | | The Pack API version, `major.minor` (2.3). |
| `needs` | object | no | `{}`: the library reaches no documents, calls no other pack, and can only compute | Members: `db` and `packs`. |
| `needs.db` | object | no | The library reaches no documents | Members: `read`, `write`. A pack whose `read` or `write` names any pattern needs the clax's `clax.json` to declare the `db` capability (`"capabilities": {"db": {…}}`), without which the clax's site refuses every document call (`missing_capability`). |
| `needs.db.read` | array of strings | no | `[]` | Collection patterns (section 3) the library may read: `db.collections`, `db.list`, `db.get`, `db.query`. Each pattern once. |
| `needs.db.write` | array of strings | no | `[]` | Collection patterns the library may write, through its one `db.batch` a call (6.3). Each pattern once. Writing does not include reading: a collection the library both reads and writes is listed in both. |
| `needs.packs` | object | no | `{}`: the library calls no other pack | Each key is the name of another pack of this clax; its value is an array of names below that pack's surface, each once: the operations of that pack this library may call (6.6). |

Every object in `pack.json` refuses a member the table does not name
(`unknown_field`), judged by the version the pack names (2.3). Every member is
given once (a JSON text that repeats a key is refused, `invalid_json`). `null`
is not "left out": a member whose value is `null` is refused
(`invalid_field`).

### 2.2 JSON Schema

The schema says the shape. The rules it cannot say (which versions are
spoken, private paths, operations that exist) are the validator's, in
section 9.

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "urn:clax:pack-api:1.0:pack",
  "title": "pack.json, Pack API 1.0",
  "type": "object",
  "required": ["clax_pack"],
  "additionalProperties": false,
  "properties": {
    "clax_pack": {
      "type": "string",
      "pattern": "^(0|[1-9][0-9]{0,8})\\.(0|[1-9][0-9]{0,8})$"
    },
    "needs": {
      "type": "object",
      "additionalProperties": false,
      "properties": {
        "db": {
          "type": "object",
          "additionalProperties": false,
          "properties": {
            "read": { "$ref": "#/$defs/patterns" },
            "write": { "$ref": "#/$defs/patterns" }
          }
        },
        "packs": {
          "type": "object",
          "propertyNames": { "pattern": "^[a-z][a-z0-9]*$", "maxLength": 64 },
          "additionalProperties": {
            "type": "array",
            "uniqueItems": true,
            "items": {
              "type": "string",
              "maxLength": 1024,
              "pattern": "^[A-Za-z_$][A-Za-z0-9_$]*(\\.[A-Za-z_$][A-Za-z0-9_$]*)*$"
            }
          }
        }
      }
    }
  },
  "$defs": {
    "patterns": {
      "type": "array",
      "uniqueItems": true,
      "items": {
        "type": "string",
        "maxLength": 1000,
        "pattern": "^(\\*|(?!\\.\\.?(/|$))[A-Za-z0-9_.~:@+-]{1,200})(/(\\*|(?!\\.\\.?(/|$))[A-Za-z0-9_.~:@+-]{1,200})/(\\*|(?!\\.\\.?(/|$))[A-Za-z0-9_.~:@+-]{1,200})){0,7}$"
      }
    }
  }
}
```

### 2.3 `clax_pack`: the version of the Pack API

`clax_pack` is the version of the Pack API the pack is written against, not a
version of the pack's contents (a pack's identity is its hash, section 8). It
is two numbers in decimal, `major.minor`, without leading zeros, each at most
nine digits. Three parts (`"1.0.0"`), a suffix (`"1.0-rc"`) or a number in
place of a string is refused (`invalid_version`), and the message says to
write `major.minor`.

A Clax speaks a set of majors, and for each the highest minor it has; this
Clax speaks 1.0 (`clax_pack::version::SPOKEN`), which `clax pack check`
prints. A Clax compares a pack's version with what it speaks so, in this
order:

1. **Major.** A major the Clax does not speak is refused
   (`unsupported_version`), and the message names the versions it speaks.
2. **Minor.** Within a spoken major, a minor at or below the highest it has is
   accepted as it is. A higher minor is refused (`unsupported_version`), since
   the pack may use what this Clax lacks; the message says which minor this
   Clax has and that a Clax speaking `major.minor` is needed.

A minor version adds and changes nothing else: a new optional field, a new
library operation. A major may change what a pack means. A pack is checked
as the version it names, not as the newest the Clax speaks: a field a later
minor adds is an unknown field, and refused, in a pack that names an
earlier one. The version is part of the pack's hash (it is in the bytes of
`pack.json`).

### 2.4 Refusals of `pack.json`

In the order a validator checks them: `missing_file` (no `pack.json`),
`too_large`, `not_text`, `hidden_character`, `invalid_json` (not JSON, or a
key repeated), `invalid_field` (the document is not an object),
`missing_field` (`clax_pack`), `invalid_version`, `unsupported_version`,
`unknown_field`, `invalid_field` (a member of the wrong type, or `null`),
`invalid_path`, `private_path`, `duplicate_entry`, `too_large` (too many
patterns), `unknown_pack`, `dependency_cycle`, `dependency_too_deep`, then,
once the surfaces read, `unknown_operation` for `needs.packs`, and
`missing_capability`; last, once every pack is checked,
`dependency_refused` (C16). Section 9 has the messages.

---

## 3. `needs.db`: collection patterns

### 3.1 Grammar

A pattern is a collection path in which any whole segment may be `*`:

- Segments are separated by `/`. There is an odd number of them, 1 to 15
  (a collection path has an odd number of segments; a document path an even
  number: `crates/clax-core/src/db.rs`).
- Each segment is `*`, or 1 to 200 bytes of ASCII letters, digits and
  `_ - . ~ : @ +`, and not `.` or `..`: the segment grammar of
  `clax_core::db::segment_ok` (`crates/clax-core/src/db.rs`).
- The whole pattern is at most 1,000 bytes (`MAX_PATH_BYTES`, `db.rs`).
- `*` is a whole segment or nothing: `card*`, `**` and `*s` are refused.

A pattern that breaks these is refused (`invalid_path`). A pattern whose
first two segments are `data` and `users` written out (`data/users/*`,
`data/users/v_1/notes`) is refused (`private_path`): it names viewers'
private documents, which a pack never reaches.

### 3.2 Matching

A pattern covers a collection path exactly when both have the same number of
segments and each segment of the pattern is `*` or equal, byte for byte, to
the path's segment at the same place. Nothing else matches:

- **A name never implies what is below it.** `cards` covers the collection
  `cards` and not `cards/c1/notes`. A pack that reaches notes under every card
  says `cards/*/notes`.
- **`*` is one segment.** It never spans `/`, and there is no pattern for "any
  depth".
- **Never a viewer's private documents.** At every call, whatever the
  patterns, a path is not covered when its first two segments are `data` and
  `users`, or when it is the prefix of a `{self}` rule the clax's own
  db rules declare (whose documents are each a viewer's) or lies under it
  (`crates/clax-core/src/db.rs`). This is why `*/*/*` does not reach
  `data/users/<viewer>`.
- **Reading and writing are apart.** `db.collections`, `db.list`, `db.get` and
  `db.query` need a `read` pattern that covers the collection; every entry of
  the library's `db.batch` (6.3) needs a `write` pattern that covers its
  collection.

A call whose collection is not covered is refused before it reaches the
store, with `forbidden` (6.2). The patterns are a check on the author: the
viewer's own level under the clax's db rules narrows every call as well
(section 7).

### 3.3 Examples

| Pattern | Collection path | Covered |
|---|---|---|
| `cards` | `cards` | yes |
| `cards` | `cards/c1/notes` | no: a name never implies what is below it |
| `cards` | `card` | no |
| `cards/*/notes` | `cards/c1/notes` | yes |
| `cards/*/notes` | `cards/c1/notes/n1/replies` | no: five segments against three |
| `cards/*/notes` | `cards/notes` | no: `cards/notes` is two segments, a document path, not a collection |
| `boards/*/columns` | `boards/b1/columns` | yes |
| `boards/*/columns` | `boards/b1/cards` | no |
| `*` | `cards` | yes |
| `*` | `boards/b1/columns` | no: `*` is one segment |
| `*/*/notes` | `cards/c1/notes` | yes |
| `*/*/*` | `data/users/v_0123456789abcdef012345` | no: a viewer's private documents are never covered |
| `data/users/*` | (any) | refused when written: `private_path` |
| `Cards` | `cards` | no: segments compare byte for byte |
| `card*` | (any) | refused when written: `invalid_path` |
| `cards/c1` | (any) | refused when written: `invalid_path`, two segments name a document |

### 3.4 `db.collections()`

The library's `db.collections()` answers only the clax's collections that a
`read` or a `write` pattern covers, among those the viewer may read, in the
order the site answers them. With no patterns it answers `[]`. It never
answers `forbidden` for `needs`.

---

## 4. `surface.d.ts`: the operations

### 4.1 The notation

A pack's surface is a host's surface (`clax_surface::parse` as
`Author::Host`, `crates/clax-pack/src/surface.rs`), written in the `.d.ts`
notation the surface crate defines (`crates/clax-surface/src/lib.rs`, "The
`.d.ts` notation", and "The checks"). In full:

```ts
/** What the pack is: its description. */
declare const board: {
  /** Every card: what the operation does, then its tags. @read */
  cards(): Promise<Card[]>;
  /** Moves a card to a column. @write @throws not_found @throws wip_limit */
  move(id: string, to: string): Promise<Card>;
  /** A namespace. */
  columns: {
    /** Every column, in order. @read */
    list(): Promise<Column[]>;
  };
};
interface Card { id: string; title: string; column: string }
interface Column {
  name: string;
  /** Documented fields are part of the definition. */
  wip_limit?: Int;
}
```

- **The file** holds one `declare const <name>: { … };` and `interface`s,
  in any order. `<name>` is the pack's directory's name (D3). `//` and `/*
  */` comments are not part of the definition; a doc comment (`/** */`)
  is, and the one on `declare const` is the pack's description.
- **Operations** are methods that return `Promise<T>`, with positional
  parameters, the optional ones (`name?: T`) last, no required one whose
  type admits `null`. Each has a doc comment: prose that says what it
  does, then its tags. A member that is an object of methods is a
  namespace (`board.columns.list`). Members end in `;` or `,`, or at a
  line break or the `}` after them.
- **Tags.** A word that starts with `@` begins the tags, and everything
  after the first tag is tags. An operation takes exactly one of `@read`,
  `@write` and `@effect` (`@spend` is refused in a host's surface, and so
  in a pack's), optionally `@once` (not on a `@read`), and `@throws
  <code>`, written once for each error code it declares (lowercase
  letters, digits and `_`, starting with a letter), none of the codes
  only Clax gives (`clax_surface::wire::CORE_CODES`).
- **Types** are `string`, `number`, `Int` (a number written without a
  fraction or exponent), `boolean`, `null`, `unknown`, string literals in
  double quotes, `true`, `false`, `T[]`, `Record<string, T>`, object types
  written inline (which document nothing), unions, and the file's
  interfaces by name. Type aliases, other generics, `any` and the rest of
  TypeScript are refused.
- **Interfaces** may `extends` others and document themselves and their
  fields. Each is declared once.

What does not read so is refused `invalid_definition` (D2), with the
surface crate's message and line.

### 4.2 What a pack's surface holds

Every operation of a pack's surface is its library's: `lib.js` exports
each, and nothing else (5.1). So a pack's surface holds operations and the
interfaces they use, and beyond what a host's surface may not hold:

- no `interface Kinds` (`invalid_definition`): a pack declares operations,
  not request kinds;
- no operation tagged `@waits` (`invalid_definition`): a library never
  waits for a person;
- no operation whose result holds a `Content` or an `Image`, written there
  or in an interface it reaches (`library_content`, D4): a library makes
  JSON values only.

A call's arguments are checked against its operation's parameters, and
its result against the result type (6.5). `@read` is a promise the
runtime keeps: nothing a `@read` call runs writes (6.3).

---

## 5. Modules and imports

A pack's library is its modules: `lib.js` and the `.js` files it imports,
directly or through others. Each is an ECMAScript module, read without
being run (`clax_pack::read_module`, `crates/clax-pack/src/module.rs`).

### 5.1 `lib.js`: the operations

`lib.js` is the pack's entry module. Each operation of the surface is one
of its static exports, an `async function` declared at its top level, and
it exports nothing else.

**The export's name is the operation's name below the surface**:

| Operation (dotted name) | Export name | Written as |
|---|---|---|
| `board.cards` | `cards` | `export async function cards() { … }` |
| `board.move` | `move` | `export async function move(id, to) { … }` |
| `board.columns.list` | `columns.list` | `async function listColumns() { … }` and `export { listColumns as "columns.list" };` |

An operation directly on the surface is exported by an `export async
function` declaration of its name. An operation in a namespace has a
dotted name, which is no identifier, so it is exported by an export
clause with a string export name (ECMAScript 2022, "arbitrary module
namespace names"), bound to a top-level `async function` declaration of
any local name. Either form may be used for an operation on the surface
(`export { moveCard as move };` is the same as the declaration form). The
name is one-to-one with the operation, and it is the name `needs.packs`
uses, so the validator compares sets of the same strings.

The set of `lib.js`'s export names must equal the surface's operations: an
operation with no export is refused (`missing_export`, E9), and an export
that names no operation is refused (`unexpected_export`, E10). An export of
anything but a top-level `async function` declaration of `lib.js` (a
`const`, a class, a generator, an imported binding) is refused
(`library_module`, E4). `lib.js` exists exactly when the surface has an
operation (`missing_file`, E1; `unexpected_file`, E2).

An operation is called with exactly as many arguments as the operation has
parameters, as `Operation::check_args` gives them back
(`crates/clax-surface/src/value.rs`): an optional argument left out is
`null`. Treat `null` as "left out".

### 5.2 Other modules

Every other `.js` file of the pack is a module `lib.js` imports, directly
or through other modules (`unused_module`, E8). It exports what other
modules of the pack import: its own top-level `const`, `function` (any
kind) and `class` declarations, by an `export` before the declaration or
an export clause naming them (`export { live, asCard as card }`). It
exports no `let` or `var` (`library_module`): an import is the value its
module exported once its top level ran (6.1), so a binding that could
change after is not exported. It may export nothing, and be imported for
what its top level does (`import "./setup.js"`).

### 5.3 Imports: within the pack

A module imports another module of its own pack by a relative specifier,
the other module's file named in full:

```js
import { allDocs, asCard, live } from "./docs.js";   // named exports
import * as wip from "./rules/wip.js";               // every export, as one object
import "./setup.js";                                 // for its top level alone
```

The specifier starts with `./` or `../`, and its segments are taken from
the importing module's directory as a path is (`.` the directory, `..` its
parent). What it names must be a `.js` file of the pack. Each import that
breaks this is refused at the importing module, at the line of its
`import` (E5):

| The specifier | Refused |
|---|---|
| a URL: `https://…`, `node:fs`, `data:…`, `//host/…` | `import_url` |
| bare: `lodash`, `docs.js` (neither `./` nor `../` starts it) | `import_bare` |
| starting with `/` (the site's root), or climbing above the pack's directory (`../../notes/x.js`) | `import_outside` |
| naming no module of the pack: a file that is not there, one that is not `.js` (`./pack.json`), a file named without its `.js` (`./docs`), an empty segment (`.//docs.js`) | `missing_module` |

A named import of a name its module does not export is refused
(`unknown_import`, E6), at the importing module's line. A default import
(`import x from …`), an import with a phase (`import defer`) or with
attributes (`with { … }`) is refused (`library_module`, E4): a module has
no default export.

Another pack is never imported: a library reaches another pack's
operations through `needs.packs` (6.6), each call checked against that
pack's surface and run with that pack's own `needs`.

### 5.4 Module syntax that is refused

Each module is parsed as a module (strict mode, top-level `await`
allowed). The parser recurses once for each level of nesting, so a
validator runs it on a stack sized from the text's bytes, enough for any
nesting the text could hold (`clax_stack`); where that stack cannot be had
the file is refused `too_large`, and no text is refused for its shape or
length. On the hosted Worker the parse runs in a wasm module of its own
(`crates/clax-checker`), whose instance a text too deep for it ends, and
the text is refused `too_large` the same way. Text that does not parse as
a module is refused (`library_syntax`, E3), which refuses a top-level
`return`, `new.target` at the top level and a name exported twice. These
early errors of strict code are refused `library_syntax` too, though the
parser leaves them to later analysis: `with`, `delete` of a plain name, a
number with a leading zero (`010`, `08`), an octal escape in a string
(`"\01"`, `"\8"`), and a name an import or an export binds declared twice
at the top level.

Then these are refused (E4), each naming the line of the first, by its
place in the text:

- `import(…)` (`dynamic_import`): a module imports the modules of its
  pack with `import` declarations, and loads nothing at run time;
- `import.meta` (`import_meta`): a pack's module has no address of its
  own;
- (`library_module`) a default import, an import with a phase or with
  attributes (5.3); `export default`, in any form, `export { f as default
  }` included; every re-export (`export * from "…"`, `export * as ns from
  "…"`, `export { a } from "…"`): a module exports its own declarations;
- (`library_module`) a top-level binding named `JSON` (the runtime uses
  the global) or `clax` (a library is given `clax`, 6.2), or whose name
  starts with `__clax` (the page module's own names, 6.1): a declaration
  at the top level, an import, or a `var` anywhere outside a function,
  which binds there;
- (`library_module`) a hashbang line (`#!…`) at the start;
- (`library_module`) `<!--` anywhere outside a string, a template, a
  regular expression and a comment: a module reads it as operators (`a
  <!--b` is `a < !(--b)`) and a script as the start of a comment, so a
  reader who takes it for a comment misreads the code. (`-->` at the start
  of a line, which a script also reads as a comment, is a syntax error in
  a module: `library_syntax`.)

Then each export against what its module's place takes (5.1, 5.2):
`library_module`, at the export's line.

### 5.5 The module graph: order, cycles and limits

- **Order.** The modules run as ECMAScript evaluates a module graph with
  no cycle: each module after every module it imports, in the order its
  imports are written, each once, `lib.js` last
  (`clax_pack::Library::order`). In the example of section 10: `docs.js`,
  `rules/wip.js`, `lib.js`.
- **No cycle.** Modules that import each other in a cycle, a module that
  imports itself included, are refused (`module_cycle`, E7), at the import
  that closes the cycle, the message naming its modules in order
  (`lib.js → a.js → b.js → a.js`). A module runs after every module it
  imports, so a cycle has no order to run in. A module that imports
  `lib.js` is in a cycle, or unused.
- **None unused.** A module `lib.js` does not reach is refused
  (`unused_module`, E8): every file of a pack is code that runs. It is
  known only once every module was read and its imports followed: a pack
  with a refused module has none of its modules refused as unused.
- **How many.** At most `Settings::modules` modules a pack (32,
  `too_many_modules`), and their bytes together at most
  `Settings::library_bytes` (16 MiB, `too_large`), each refused at B6, for
  the pack as a whole, before any module is read. Depth has no bound of
  its own: a chain of imports passes through each module once, so it is
  no longer than the number of modules, and nothing recurses for each
  level when the modules run (6.1).
- **Where a refusal is.** Every refusal of a module names that module's
  file, from the clax's root (`packs/board/rules/wip.js`), and a line of
  it when one decides: an import's refusal (E5 to E7) is at the importing
  module's `import` line.

---

## 6. The library runtime

A pack's library runs in the clax's page, in the viewer's browser, when
the page calls one of its operations (section 7): `web/bridge/src/pack/`,
whose code this section describes.

### 6.1 The page module: from a pack's modules to what the page runs

The site serves a pack's library to the page as one ES module
(`clax_pack::Library::page_module`), made by Clax from the version's
modules, never from text a request carries. Its default export is an async
function whose parameter is `clax`; a call of operation `op` with the
checked arguments `A` calls it with `clax`, `op` and `A`, and it runs every
module of the pack and then the operation:

```js
export default async function (clax) { const __claxM1 = await __claxModule1(); const __claxM2 = await __claxModule2(); const { ["allDocs"]: allDocs, ["asCard"]: asCard, ["live"]: live } = __claxM1; const { ["overLimit"]: overLimit } = __claxM2; <lib.js line 1>
<lib.js lines 2…>
switch (arguments[1]) { case "cards": return await cards(...arguments[2]); case "columns.list": return await listColumns(...arguments[2]); case "move": return await move(...arguments[2]); }
throw new TypeError("no library operation " + arguments[1]);
async function __claxModule1() { <docs.js line 1>
<docs.js lines 2…>
return { __proto__: null, ["allDocs"]: allDocs, ["asCard"]: asCard, ["live"]: live };
}
async function __claxModule2() { const { ["live"]: live } = __claxM1; <rules/wip.js line 1>
<rules/wip.js lines 2…>
return { __proto__: null, ["overLimit"]: overLimit };
}
}
```

- **Each module's text is its own**, with its `import` declarations and
  its export syntax (`export` before a declaration, an export clause)
  replaced by spaces, byte for byte, its line feeds kept. So line `N` of
  `lib.js` is line `N` of the page module, and line `N` of another module
  is the page module's line `line + N - 1`, where `line` is that module's
  first line there, which the pack's descriptor gives (`modules`, 7.3).
  The runtime names the file and line of an error a library throws from
  them (6.5).
- **Every module but `lib.js` is a function** declared after `lib.js`'s
  text, called once, in the order of 5.5, on `lib.js`'s first line,
  before any of its code. What it returns is its exports, an object with
  no prototype. Each module that imports it reads that object once, on its
  own first line, into `const` bindings of the names it imports (or one
  binding of the whole object, for `import * as`). So an import is the
  value its module exported once its top level ran; a module whose top
  level awaits makes those after it wait.
- **Each call runs the function anew**: every module's top level is fresh
  for every call, and its `clax` is the call's own parameter, which no
  other call shares and every module of the call sees.
- **The page module's names**: `arguments` cannot be bound in strict
  code, so the call line uses no name the library could shadow but the
  exports' own, and the operation's name is compared, never looked up on
  an object; no module declares a name that starts with `__clax` (5.4).
- **One module of `lib.js` alone** is the first line, the call and the
  throw lines and the closing brace.

The page loads the module from the site's address, which names the
SHA-256 of its text (7.3), so a browser caches one text under one address.

### 6.2 Globals and the `clax` object

A library sees the page's globals (section 7 says what that means), and
`clax`, below. What it must not assume is in 7.4.

The library's `clax` holds the four read operations of Clax's own `db`,
quoted from `crates/clax-bot/src/clax.d.ts` (`db.collections`, `db.list`,
`db.get` and `db.query`, with the interfaces they use), one write
operation, `db.batch`, and the function `clax.error`; and, for each pack
`needs.packs` names, `clax.<pack>`, holding the operations it names (6.6).
The declaration without `clax.error` and the packs is
`crates/clax-pack/src/library.d.ts`, which a test holds equal to this
text, and its four reads to Clax's:

```ts
declare const clax: {
  db: {
    /** The artifact's document collections. @read @throws forbidden */
    collections(): Promise<string[]>;
    /** A page of a collection's documents. @read @throws forbidden @throws not_found @throws invalid */
    list(collection: string, opts?: { limit?: Int; cursor?: string }): Promise<DocPage>;
    /** One document, or null. @read @throws forbidden @throws invalid */
    get(collection: string, id: string): Promise<Doc | null>;
    /** Every document matching a query (field equality: {field: value}), however many pages they take; `too_large` past the store's bound on an unlimited query. @read @throws forbidden @throws invalid @throws too_large */
    query(collection: string, q: Record<string, unknown>): Promise<Doc[]>;
    /** Writes up to 50 documents at once: all land or none do. Each update and delete pins `if_version`, and so does a set of a document this call read. A library makes at most one batch a call. @write @throws forbidden @throws conflict @throws not_found @throws too_large @throws quota_exceeded @throws invalid @throws one_write */
    batch(writes: DocWrite[]): Promise<DocRef[]>;
  };
  /** Pack API: an error that ends the operation with `code` (6.4). Not a host call. */
  error(code: string, message?: string): Error;
};
interface Doc {
  id: string;
  version: Int;
  data: unknown;
}
interface DocPage {
  docs: Doc[];
  next_cursor?: string | null;
}
interface DocWrite {
  op: "set" | "update" | "delete";
  collection: string;
  id: string;
  /** set: the whole document; update: the fields to merge; delete: left out. */
  data?: Record<string, unknown>;
  if_version?: Int;
}
interface DocRef {
  id: string;
  version: Int;
}
```

`db.set`, `db.update` and `db.delete` are not offered to a library: its
`clax.db` has no such properties, so calling one is a `TypeError`, and the
call ends `provider_error` (6.5).

Each inner call (a call of `clax`'s) is made as a sandboxed script's is:
counted, its arguments' JSON measured in UTF-8 when the library makes it,
sent one at a time once the library has run all it can, and never once
its body has settled. Each is checked, in this order, and a call that
fails a check rejects with a host error and never reaches the site:

1. Its arguments against the declaration above
   (`Operation::check_args`), and a batch entry's `if_version` and a
   list's `limit` a whole number from 0: `invalid_args`.
2. For `db.batch`: that the call has made no earlier `db.batch`, whatever
   that one's outcome: `one_write` (6.3); then that no operation tagged
   `@read` is running at or above this library (6.6): `forbidden`.
3. Each collection the call names against `needs` (3.2): a read operation
   needs a `read` pattern that covers its collection, and every entry of a
   batch a `write` pattern; a document's collection is that of the path
   `<collection>/<id>`, so an ID that holds `/` names a collection below;
   no path under `data/users` or a `{self}` prefix is covered: `forbidden`,
   with a message naming the collection and saying it is outside the
   pack's `needs`, or that it is private to each viewer for a private
   path. `db.collections()` is not checked; its answer is filtered (3.4).
4. For `db.batch`: the pinning rule of 6.3: `invalid`, naming the entry.
5. The site's own checks, as the viewer, at the viewer's level under the
   clax's db rules: `forbidden`, a document the viewer may not read or
   write being absent (a read answers `null` or leaves it out, a batch
   entry on it fails `not_found`), and the codes each operation declares.

`db.query` answers every document that matches, paging through the site
as long as it takes, up to the store's bound on a query without a limit
(32 MiB of the documents' JSON): past it the call rejects with
`too_large`, never with part of the answer. `db.list` answers one page and
the cursor of the next.

### 6.3 One write a call: `db.batch`

A library call makes at most one write, and that write is all-or-nothing.
The library reads what it needs, then sends one `clax.db.batch` of sets,
updates and deletes, and returns.

- **One batch.** A second `db.batch` in the same library call, after a first
  that succeeded or failed, rejects with `one_write` and reaches nothing. A
  library that changes several documents puts them in one batch.
- **None from a read.** A call of an operation tagged `@read` writes
  nothing: its `db.batch` rejects with `forbidden` and reaches nothing, and
  so does every write below it (6.6).
- **All or nothing.** The batch goes to the clax's site as its document
  batch: up to 50 writes in one transaction, each document at most once,
  all land or none do. A failure leaves every document as it was.
- **Pinned to the version read.** Every `update` and `delete` entry carries
  `if_version`. A `set` of a document that this library call read and found
  (through `get`, `list` or `query`) carries `if_version`, and the pin of
  every entry on a document this call read equals the version of this
  call's last read of that document. An `update` or `delete` of a document
  this call did not read keeps the pin it carries (taken from the
  arguments, say); one of a document this call read as absent has no
  version to pin. An entry that breaks this rejects the whole batch with
  `invalid`, naming the entry's index. A `set` of a document this call did
  not read, or read as absent, carries no pin and creates the document: if
  it exists when the batch lands, the batch rejects with `conflict`, naming
  the entry. It is never last-writer-wins.
- **A batch guards only the documents it writes.** A pin is checked for an
  entry of the batch and for nothing else, so a document the call read and
  did not write may change before the batch lands. A rule that spans
  documents (a column's limit over its cards) holds only when every call
  that could break it writes one document they all share, pinned. The
  example's `move` writes the target column for this reason (section 10).
- **Conflict is passed on, never retried.** When another write landed
  first, the batch rejects with `conflict`, naming the entry. The library
  passes it on, by not catching it or by rethrowing it, and the operation
  ends with `conflict` (6.5); the page may call the operation again, which
  is a new call with fresh reads.
- **The answer.** On success, one `DocRef` per entry, in the entry order,
  with the new version (a delete's is the version it deleted).

### 6.4 Failing an operation: `clax.error(code, message?)`

`clax.error(code, message)` returns, and does not throw, an `Error` whose
`name` is `"HostError"`, whose `code` is `code`, whose `message` is
`message` (or `code` when `message` is left out or not a string). It is
one of the runtime's own host errors, known by identity as those an inner
call rejects with are: an object made to look like one is not. A library
ends an operation with a code by throwing it:

```js
throw clax.error("not_found", `there is no card ${id}`);
```

`code` is lowercase letters, digits and `_`, starting with a letter, at
most 64 bytes; any other `code` makes `clax.error` throw a `TypeError`,
which settles the call `provider_error`. The message a call settles with
is cut to 4 KiB (`clax_pack::runtime::MESSAGE_BYTES`), on a character's
boundary.

### 6.5 How a call ends

Before the library runs, its arguments are checked against the pack's
surface (`invalid_args`). Then the library runs, and its call settles as
the page sees it: a value, or a rejection with the root contract's
`HostError` (`name` `"HostError"`, `code`, `retryable`; for a batch entry,
`op` and `path`) whose `code` is:

| The library | The call settles as |
|---|---|
| Returns a value that the operation's result type accepts (`Operation::check_result`). A return of `undefined`, a function or a symbol (no JSON), or no `return`, is `null`. | That value |
| Returns a value the result type refuses, or one whose JSON is over the result limit (6.7) | `invalid_result` |
| Throws a host error with the code `conflict` or `forbidden`, from wherever it came: a batch's or a read's, uncaught or rethrown, or the library's own `clax.error("forbidden", …)` | That code and its message, whatever the operation declares |
| Throws any other host error (its own `clax.error`, or an inner call's rejection it did not catch) whose code the operation declares with `@throws` | That code and its message |
| Throws a host error whose code the operation does not declare (such as an uncaught `one_write` or `invalid`), a code only Clax's core gives (`CORE_CODES`), or `unavailable`, which a library never is | `invalid_result`, the message naming the code |
| Does not catch the `provider_error` of its call of another pack's library (6.6): that library failed, and so the call does | `provider_error`, the message naming the dependency's failure |
| Throws anything else (a `TypeError`, such as from calling `clax.db.set`), returns a value `JSON.stringify` cannot write (a `BigInt`, a cycle), makes more inner calls than 6.7 allows, or awaits what never settles once no inner call is queued or out | `provider_error`, the message naming the cause and, where the error's stack names a line of the page module, the module's file and line (`board.move failed at packs/board/rules/wip.js:9: TypeError: …`) |
| Is stopped because the site did not answer a request (a network failure) before its batch was sent | `unavailable`, retryable |
| Is stopped so after its batch was sent | `unknown_outcome`: the batch may have landed |

`retryable` is `true` for `conflict` (calling again reads afresh) and
`unavailable` (nothing that may have been written was sent), and `false`
for every other code, `unknown_outcome` included. Whatever the ending, the
call's batch either landed whole or not at all, so no ending leaves half a
change.

### 6.6 Calls across packs: `needs.packs`

A pack may use other packs of the same clax. A dependency is a declared,
checked call, never an import (5.3).

- **Declared.** `needs.packs` (2.1) names each pack this library may call and
  which of its operations. A name that is not a pack listed in `clax.json` is
  refused (`unknown_pack`); a pack that names itself, or dependencies that
  form a cycle, are refused (`dependency_cycle`), and so is a pack from
  which a chain of dependencies passes through more than 4 packs, itself
  included (`dependency_too_deep`, `clax_pack::MAX_CHAIN`); an operation
  the named pack does not have is refused (`unknown_operation`).
- **Called.** For each declared operation the library's `clax` holds
  `clax.<pack>.<operation>(…)`, with the declaration the other pack's
  surface gives it. A call is an inner call, checked against that surface
  (`invalid_args`), and answered by the other pack's library, as the
  version the page is carries it, in a call of its own one level below,
  while the caller waits: with that pack's own `clax` and `needs` and
  nothing of the caller's. It settles as 6.5 says; an error comes back to
  the caller as a host error with its code, which the caller may catch or
  pass on. An operation not declared is not a property of `clax.<pack>`.
- **One write.** A call to an operation that is not tagged `@read` is the
  calling library's one write (6.3): after it, a `db.batch` or another such
  call rejects `one_write`, and after a `db.batch` such a call does.
- **Nothing written below a read.** While a call of an operation tagged
  `@read` runs, a `db.batch`, or a call of an operation not tagged `@read`,
  by its library or by any library below it, rejects `forbidden` and
  reaches nothing.
- **One budget.** The chain spends the outer call's limits together: every
  inner call, at every level, counts toward the one limit of inner calls
  (6.7), and a chain is at most `MAX_CHAIN` deep.
- **A dependency's failure.** A call of another pack's library that fails
  `provider_error` rejects with that code, which the caller may catch; not
  caught, the caller's call settles `provider_error` too (6.5).
- **Bound together.** A pack's hash covers the hashes of the packs it
  depends on (section 8), so a change to one changes the hashes of those
  that depend on it, and the page loads a pack with every pack it depends
  on, from one version.

### 6.7 Limits

`crates/clax-pack/src/runtime.rs` holds them; the page's runtime repeats
them, and the conformance fixture (`crates/clax-pack/conformance/page`)
holds the two equal. They are the bounds Clax's script sandbox holds a
script call to (`clax_bot_sandbox::Limits::default()`):

| Bound | Value | Past it |
|---|---|---|
| Inner calls of one call and every call below it | 200 (`MAX_CALLS`) | `provider_error` |
| One inner call's arguments, as JSON | 256 KiB (`MAX_CALL_ARGS_BYTES`) | the call rejects with a `TypeError` |
| A call's result, as JSON | 64 KiB (`MAX_RESULT_BYTES`) | `invalid_result` |
| The message a call settles with | 4 KiB (`MESSAGE_BYTES`) | cut |
| How deep a value nests | 128 levels | `provider_error` |

CPU, memory and logs are the viewer's browser's: no bound of the
runtime's.

---

## 7. The page's `clax.pack(name)`

### 7.1 What it gives

The clax's own page calls a pack's library through `clax.pack(name)`, a
member of the page runtime's root contract `clax@1.1`
(`web/contract/clax/1.1/clax.d.ts`: `Clax.pack`, `Pack`,
`PackErrorCode`), which is root `clax@1.0` with `pack` added. A page that
calls it declares `"contract": "clax@1.1"` in its `clax.json`, so a Clax
that serves only root 1.0 refuses the publish (`contract_unsupported`)
rather than serving a page with no `pack`.

```js
const board = await clax.pack("board"); // null where the page cannot have it
if (board) {
  const card = await board.move("c1", "Doing");
  const columns = await board["columns.list"]();
}
```

`clax.pack(name)` resolves an object with one async function per
operation of the pack, under its name below the surface (5.1). It resolves
`null` for a name that is no pack of the page's version, where the page
cannot load the pack's module or the module of a pack it depends on (6.6),
and where the page's host does not offer packs. It never rejects, and is
memoised per name for the page's life. A draft preview has no bridge, so
no `clax.pack`.

### 7.2 Binding: the version the page is

A pack is part of the clax's source, as its page's files are: it needs no
approval, every viewer of the page gets it, and publishing a version is
all that puts it to use. A page runs the packs its own version carries,
each with the packs it depends on from that same version, never another
hash: a version published after the page loaded is not seen until it
reloads. A version whose packs are refused is never published (section
9), so every pack a version carries is valid.

### 7.3 The site's routes

The page reads a pack from the clax's site, under its access check, so a
link viewer, a guest, a visitor of a site open to the world and the owner
each get what the page gets (`crates/clax-server/src/routes/packs.rs`):

- `GET /_clax/api/packs/<name>?version=<n>`: the pack's descriptor,
  `{name, clax_pack, hash, needs, surface, library, self_prefixes,
  module, modules}`: its Pack API version and hash, `needs`, its surface in
  the canonical manifest notation, its operations, the collection prefixes
  the clax's current db rules keep private to each viewer (3.2), the site
  API path of its module
  (`packs/<name>/lib.mjs?version=<n>&sha256=<hex>`, `null` with no
  library), and where each of its modules is in that module,
  `[{path, line, lines}]` (6.1). `no-store`.
- `GET /_clax/api/packs/<name>/lib.mjs?version=<n>&sha256=<hex>`: the page
  module (6.1), `text/javascript`, cached for good: its address names the
  SHA-256 of its text, which a request must give.
- `GET /_clax/api/docs:collections`: the collections the viewer may read,
  which a library's `db.collections()` filters (3.4).

The library's reads and its batch go to the site's document routes as
the page's own `db` calls do: they are the viewer's own requests, and no
compute is charged for them.

### 7.4 What a library must not assume

It runs in the page, as the viewer, at the viewer's level under the
clax's own db rules. `needs` and the one-write rule are applied as a check
on the author and not as a wall: the page's own `db` can write the same
collections. The library shares the page's globals: state may outlive a
call, and `fetch`, `document` and `window` exist; the clock and
`Math.random` are the browser's. A library relies on ECMAScript 2022's
built-ins and `clax` only: having `fetch` is not being able to wait for it,
since a library that awaits a promise no inner call settles (`fetch`, a
timer, an event), with no inner call queued or out, ends `provider_error`
("the script awaited a promise that never settles").

---

## 8. The pack hash

A pack is named by its hash: `clax pack check` prints it, and the site's
descriptor gives it. Two implementations agree on it so:

1. Take every file of the pack. After validation (1.2) these are regular
   files only, every path ASCII, every file UTF-8 with line feeds only, no
   byte-order mark and no carriage return.
2. For each file, `P` is its path relative to the pack's directory, segments
   joined by `/`, with no leading `./` (`rules/wip.js`), and `D` is the
   SHA-256 of its bytes exactly as stored, in 64 lowercase hex digits.
3. Sort the files by `P`, comparing bytes (for ASCII paths, the order of
   `LC_ALL=C sort`).
4. The listing is, for each file in that order, `D`, two spaces, `P` and a
   line feed: the format of `shasum -a 256`'s output. A pack with
   dependencies (`needs.packs`, 6.6) has, before its files' lines, one line
   for each pack it depends on, in the byte order of their names: that pack's
   own hash in hex, two spaces, `@` and its name, and a line feed. `@` cannot
   start a path of a pack (1.2). A pack with no dependencies has no such
   line, so its hash is the hash of its files alone.
5. The pack hash is the SHA-256 of the listing's bytes, in lowercase hex,
   shown as `sha256:<hex>`.

Text encoding and line endings are not normalised, because they cannot vary:
a file that is not UTF-8, carries a byte-order mark or holds a carriage
return is refused before any hash is taken (`not_text`). So a checkout that
turns line feeds into CRLF is refused rather than hashed as a different pack.

The hash covers every file of the pack: `pack.json` (so the Pack API
version), the surface (so the pack's name), and every module. It does not
cover `clax.json` or anything outside `packs/<name>/`. Directories are not
listed: a directory with no file is not part of the pack.

The listing can be made with standard tools:

```text
cd packs/board
{
  # A pack with dependencies (needs.packs) first lists each, in the byte
  # order of their names: its pack hash's hex, two spaces, `@` and its name.
  find . -type f | sed 's|^\./||' | LC_ALL=C sort |
    while read -r p; do printf '%s  %s\n' "$(shasum -a 256 "$p" | cut -d' ' -f1)" "$p"; done
} | shasum -a 256
```

---

## 9. Every refusal, in the order a validator checks

A publish that carries packs, and `clax pack check`, run these checks. A
publish refused by them is 400 `invalid_pack`, its error object listing
each refusal under `refusals` (`{file, place, code, message}`); a Clax
that cannot check packs (a store with no check installed; every Clax
installs one) refuses the version `packs_unavailable` before any of them.
Each refusal names the file (its path from the clax's root, such as
`packs/board/rules/wip.js`), the place in it (a JSON Pointer such as
`/needs/db/read/2`, or a line of a module or of `surface.d.ts`), and what
is wrong, showing any value it quotes cut short and escaped.

The validator reports every refusal it finds, up to `Settings::refusals`
(1.4), then how many files have a refusal it leaves out. Within one file
it stops at that file's first refusal. A check that needs an earlier
stage's result is skipped when that stage failed. C14 reads the other
pack's surface, so every surface is read (D) before it, and a dependency on
a pack whose surface is refused is not checked.

| # | Code | Refused when | The message names |
|---|---|---|---|
| **A** | | **The clax** | |
| A1 | `invalid_field` | `clax.json`'s `packs` is not an array of strings, or a publish refuses `clax.json` (`clax_core::manifest::parse`, `clax_core::capabilities::validate`). A key given twice, or text that is not JSON, is refused here `invalid_json`, though Clax's reader takes the last of a repeated key | The member, or the reader's message |
| A2 | `duplicate_entry` | A name is listed twice in `packs` | The name |
| A3 | `invalid_name` | A listed name breaks the pack grammar (1.3) | The name, the grammar |
| A4 | `missing_pack` | A listed name has no directory `packs/<name>/` holding a file | The name |
| A5 | `unlisted_pack` | A directory under `packs/` is not listed | The directory |
| A6 | `too_many_packs` | More packs than `Settings::packs` (7); the packs listed past the limit are not checked | The count, the limit |
| **B** | | **A pack's files** | |
| B1 | `unexpected_file` | A path breaks 1.2's path rules (a segment starting with `.`, a character outside the set, too deep), or a file is in no place of the layout (not `pack.json`, `surface.d.ts` or a `.js` module), or a path is not a regular file (a symbolic link); a file directly in `packs/` | The path |
| B2 | `missing_file` | `pack.json` or `surface.d.ts` is missing | The file |
| B3 | `too_large` | A file is over its size limit (1.4) | The path, its size, the limit |
| B4 | `not_text` | A file is not UTF-8, starts with a byte-order mark, or holds a carriage return or a control character other than tab and line feed | The path, the line, the byte's code |
| B5 | `hidden_character` | A file holds a character `clax_surface::hidden` refuses, or a line or paragraph separator | The path, the line, the code point (never the character) |
| B6 | `too_many_modules`, `too_large` | The pack holds more modules than `Settings::modules`, or its modules hold more bytes together than `Settings::library_bytes`; refused for the pack's directory, and no module is read | The count, or the bytes, and the limit |
| **C** | | **`pack.json`** | |
| C1 | `invalid_json` | It is not JSON, or an object repeats a key | The line |
| C2 | `invalid_field` | The document is not an object | The pointer `""` |
| C3 | `missing_field` | `clax_pack` is missing | The member |
| C4 | `invalid_version` | `clax_pack` is not `major.minor` (2.3): three parts, a suffix, a leading zero, not a string | The value, "write major.minor" |
| C5 | `unsupported_version` | The major is not spoken, or the minor is higher than this Clax has (2.3) | The version; the versions this Clax speaks; for a minor, the Clax version needed |
| C6 | `unknown_field` | A member the named version does not have | The pointer |
| C7 | `invalid_field` | A member of the wrong type, `null`, or a key of `needs.packs` or an operation it names that breaks its grammar (2.2) | The pointer, the type expected |
| C8 | `invalid_path` | A `needs.db` pattern breaks the grammar of 3.1 | The pointer, the pattern |
| C9 | `private_path` | A pattern starts with `data/users` | The pointer, the pattern |
| C10 | `duplicate_entry` | A pattern repeated in one list, or an operation repeated in a list of `needs.packs` | The pointer |
| C11 | `too_large` | More patterns in a list than `Settings::patterns` | The list, the limit |
| C12 | `unknown_pack` | A key of `needs.packs` is not a pack listed in `clax.json` | The pointer, the name |
| C13 | `dependency_cycle`, `dependency_too_deep` | A pack names itself in `needs.packs`, or the dependencies form a cycle; or a chain of dependencies from the pack passes through more than 4 packs (`clax_pack::MAX_CHAIN`) | The packs of the cycle, in order; or the first such chain to its fifth pack |
| C14 | `unknown_operation` | `needs.packs` names an operation the other pack does not have | The pointer, the name |
| C15 | `missing_capability` | `needs.db` names a pattern and `clax.json` declares no `db` capability (2.1) | The pointer `/needs/db`, the capability |
| C16 | `dependency_refused` | A pack that passed its own checks depends on a pack that is refused | The pointer `/needs/packs/<pack>`, the pack |
| **D** | | **`surface.d.ts`** | |
| D1 | `reserved_name` | The pack's name is reserved (1.3). Checked on the directory's name before the file is read | The name, why it is reserved |
| D2 | `invalid_definition` | It does not read as a host's surface in the notation of 4.1 (`clax_surface::parse` as `Author::Host`), declares `interface Kinds`, or tags an operation `@waits` (4.2) | The surface crate's message, or what 4.2 refuses; the line |
| D3 | `name_mismatch` | Its `declare const` name is not the directory's | Both names |
| D4 | `library_content` | An operation's result type holds `Content` or `Image`, written there or in an interface it reaches (4.2) | The operation |
| **E** | | **The modules** | |
| E1 | `missing_file` | The surface has an operation and there is no `lib.js` | The operations |
| E2 | `unexpected_file` | There is a `lib.js` and the surface has no operation | `lib.js` |
| E3 | `library_syntax`, `too_large` | A module does not parse as a module, holds an early error of strict code 5.4 lists, or declares a name an import or an export binds twice; `too_large` when the system will not give the stack its parse needs (5.4) | The parser's message, the line |
| E4 | `library_module`, `dynamic_import`, `import_meta` | A module uses syntax 5.4 refuses, or exports what its place does not take (5.1, 5.2) | The construct, the line |
| E5 | `import_url`, `import_bare`, `import_outside`, `missing_module` | An import's specifier is a URL, bare, leads outside the pack, or names no module of the pack (5.3) | The specifier, the line of the import |
| E6 | `unknown_import` | A named import of a name its module does not export | The name, the module, what it exports; the line |
| E7 | `module_cycle` | Modules import each other in a cycle (5.5) | The modules of the cycle, in order; the line of the import that closes it |
| E8 | `unused_module` | A module `lib.js` does not reach, directly or through others (5.5); checked once every module of the pack was read and its imports followed | The module |
| E9 | `missing_export` | An operation of the surface has no export of its name below the surface in `lib.js` | The operations missing |
| E10 | `unexpected_export` | An export of `lib.js` names no operation | The export name, the line |

Not checked here, because the files cannot decide them: whether the viewer
may reach a collection (on every call, `forbidden`, 6.2), and whether a
library's code does what its surface says (its calls settle as 6.5 says).

---

## 10. A complete example: the `board` pack

A kanban board. Cards are documents of `cards` (ID: the card's; body:
`title`, `column`, and `archived` when archived). Columns are documents of
`columns` (ID: the column's name; body: `position`, `wip_limit` when the
column has one, and `revision`, which a move into a limited column
raises). The library is three modules: `lib.js` answers `cards`, `move`
and `columns.list`, reading through `docs.js` and asking `rules/wip.js`
whether a column has room. `crates/clax-pack/fixtures/board` holds these
files, byte for byte.

### `clax.json`

```json
{"contract": "clax@1.1", "capabilities": {"db": {}}, "packs": ["board"]}
```

### `packs/board/pack.json`

```json
{
  "clax_pack": "1.0",
  "needs": {
    "db": { "read": ["cards", "columns"], "write": ["cards", "columns"] }
  }
}
```

### `packs/board/surface.d.ts`

```ts
/** A kanban board. Cards have exactly one column. Never delete a card: archive it. */
declare const board: {
  /** Every card that is not archived. @read */
  cards(): Promise<Card[]>;
  /** Moves a card to a column, within the column's work-in-progress limit. @write @throws not_found @throws wip_limit @throws conflict */
  move(id: string, to: string): Promise<Card>;
  /** A column's name is its document ID; columns are shown by `position`. */
  columns: {
    /** Every column, in order, with its work-in-progress limit when it has one. @read */
    list(): Promise<Column[]>;
  };
};
interface Card {
  id: string;
  title: string;
  column: string;
}
interface Column {
  name: string;
  /** The most cards the column may hold; none when left out. */
  wip_limit?: Int;
}
```

### `packs/board/lib.js`

```js
// The board's operations. Reading the documents is docs.js's, and a
// column's work-in-progress limit rules/wip.js's.
import { allDocs, asCard, live } from "./docs.js";
import { overLimit } from "./rules/wip.js";

export async function cards() {
  return live(await allDocs("cards")).map(asCard);
}

export async function move(id, to) {
  const card = await clax.db.get("cards", id);
  if (card === null || card.data.archived) {
    throw clax.error("not_found", `there is no card ${id}`);
  }
  const column = await clax.db.get("columns", to);
  if (column === null) {
    throw clax.error("not_found", `there is no column ${to}`);
  }
  const writes = [
    { op: "update", collection: "cards", id, data: { column: to }, if_version: card.version },
  ];
  if (card.data.column !== to) {
    const over = await overLimit(column);
    if (over !== null) {
      throw clax.error("wip_limit", over);
    }
    if (typeof column.data.wip_limit === "number") {
      // The limit spans documents, and a batch guards only what it
      // writes. Every move into a limited column also writes the column,
      // pinned, so two such moves at once cannot both land.
      writes.push({
        op: "update",
        collection: "columns",
        id: to,
        data: { revision: (column.data.revision ?? 0) + 1 },
        if_version: column.version,
      });
    }
  }
  // The call's one write: a batch, pinned to the versions read. A conflict
  // (someone moved the card, or moved a card into the column, first) ends
  // the call with that code, which move declares; the library never
  // retries.
  await clax.db.batch(writes);
  return { id, title: card.data.title, column: to };
}

async function listColumns() {
  const docs = await allDocs("columns");
  docs.sort((a, b) => a.data.position - b.data.position);
  return docs.map((d) =>
    typeof d.data.wip_limit === "number" ? { name: d.id, wip_limit: d.data.wip_limit } : { name: d.id },
  );
}

export { listColumns as "columns.list" };
```

### `packs/board/docs.js`

```js
// The board's documents as its operations read them.

// Every document of a collection, following the pages of db.list.
export async function allDocs(collection) {
  const docs = [];
  let cursor = null;
  do {
    const page = await clax.db.list(collection, cursor === null ? {} : { cursor });
    docs.push(...page.docs);
    cursor = page.next_cursor ?? null;
  } while (cursor !== null);
  return docs;
}

// The documents that are not archived.
export function live(docs) {
  return docs.filter((d) => !d.data.archived);
}

export function asCard(doc) {
  return { id: doc.id, title: doc.data.title, column: doc.data.column };
}
```

### `packs/board/rules/wip.js`

```js
// A column's work-in-progress limit: the most cards that are not
// archived it may hold, when its `wip_limit` gives one.
import { live } from "../docs.js";

// Why one more card may not move into `column` (a document of
// `columns`), or null when it may.
export async function overLimit(column) {
  const limit = column.data.wip_limit;
  if (typeof limit !== "number") {
    return null;
  }
  const held = live(await clax.db.query("cards", { column: column.id }));
  return held.length >= limit ? `${column.id} holds ${held.length} cards; its limit is ${limit}` : null;
}
```

### The pack hash

The listing of section 8 for these files:

```text
4ebbbf8391b135afd08c85d2fc28ede6a590b1e9798e506bb643425912ce20a3  docs.js
f35b9bc4b19aa594c53ce4e8fc22f6c318fe8b2527cff21263ce9b69eb973c4a  lib.js
41b8dc807c16f1e19d9adcd5248da334e85bb6e3fd0dfac13a4391a361898e1d  pack.json
3ddc00546ac755a4b0ff0d586d2493c26d06aa24a3621418e34117c0d9cae6e8  rules/wip.js
709eb878430974093bd8dac32fe73886ced0e9e5d987d2151208488c8ca8cbc5  surface.d.ts
```

and the pack hash, the SHA-256 of those bytes: `sha256:4807e783ba664ab146624035a99f57050999483df65ac94e19a0803de8298bb7`.

### The example checked against the rules

- **Layout (1).** `pack.json`, `surface.d.ts` and three modules, one in a
  directory; no other file. Every file is ASCII with line feeds only.
- **`pack.json` (2, 3).** `clax_pack` is `1.0`, two parts. `cards` and
  `columns` are one-segment collection patterns, each in `read` and in
  `write`; `clax.json` declares `db`.
- **Surface (4).** One `declare const board`, every operation documented
  with one access tag, `@throws` codes in the grammar and none a core
  code; `Card` and `Column` are declared; no kind, no `@waits`, no
  `Content`.
- **Modules (5).** `lib.js` exports `cards` and `move` (declarations) and
  `columns.list` (a clause, bound to the top-level `async function
  listColumns`): the surface's operations. `docs.js` exports three
  functions; `rules/wip.js` one. `lib.js` imports `./docs.js` and
  `./rules/wip.js`; `rules/wip.js` imports `../docs.js`, which resolves to
  `docs.js` inside the pack. Each name imported is exported; there is no
  cycle; every module is reached. They run `docs.js`, `rules/wip.js`,
  `lib.js` (5.5), and in the page module `lib.js` is lines 1 to 56,
  `docs.js` starts on line 60 and `rules/wip.js` on line 85 (6.1).
- **Library calls against `needs` and the one-write rule (6.2, 6.3).**
  `cards` and `columns.list` only read (`db.list` of `cards`, of
  `columns`). `move` reads `cards` and `columns` (`get`, and `query` in
  `rules/wip.js`), then makes its one write: a `db.batch` of an `update`
  of `cards/<id>` and, when the target column has a limit, an `update` of
  `columns/<to>`, each pinned to the version it read. Two moves into one
  limited column both write that column, so the second answers `conflict`
  and the limit holds.
