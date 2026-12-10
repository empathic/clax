# Pack API 1.0: reference

Status: built on the branch `claxbot-packs`, not yet on main, except where
this text says otherwise. Built: the validator and `clax pack check`
(sections 1 to 6, 10, 11), the library runtime and `clax pack test`
(sections 7.1 to 7.6, 8), binding, tests in the publish and data versions
(section 9), runs of a pack's agent (5.5, 6.5, 6.6, 11.2), the page's use of
a pack and the `bot` capability (8.11, 8.12), and long-lived state (13,
`kept`), and evals (7.7: the case format, its judging, running trials on
fixture scopes, their results kept and `clax pack eval`). Not built: run
state (`state`, 13), child runs, and the retirement of a Pack API
major (2.3).
A native daemon runs packs whether it serves a person's own Clax or a
hosted one; there the page's maker stands where the owner stands on a
person's own Clax. The hosted Worker checks and tests a version's packs at
a publish, serves their libraries to the clax's page, binds its packs into
its ClaxBot runs, their libraries run in its sandbox, serves the page's
`bot` capability and agent runs, and runs evals (9.2).

This document specifies what the
design `docs/superpowers/specs/2026-11-30-claxbot-packs-design.md`, section 5
("Packs: the unit of functionality"), describes by example, so that an author can write a valid pack
from it alone and an implementer can write the validator and the library
runtime. Where the design is silent this document decides, and section 14
lists every such decision with the alternative. Where it differs from the
code on the branch, the code is what Clax does.

This text is Pack API 1.1. Pack API 1.0 is this text without what 1.1
adds, each place marked "(1.1)": evals (section 7.7), and the fixture files
below `cases/fixtures/` they name (1.2). A pack that names 1.0 is checked as
1.0, and keeps its hash and test results. A manifest names a
version as `major.minor` only (`"clax_pack": "1.0"`). Patch numbers belong to the specification's text: a
correction of these words is published as text revision 1.0.1, 1.0.2 and so
on, never changes what a pack means, and never appears in a manifest, so it
never changes a pack's hash.

Terms. A *clax* is a page Clax hosts (plural *claxen*). A *pack* is one
directory of a clax holding one piece of functionality: a surface, the code
that answers it, skills, agents and cases. Everything in it is data, typed
values and the plain text they name, apart from one file of code, `lib.js`.
A *surface* is a set of typed operations and request kinds written in the
`.d.ts` notation of `crates/clax-surface/src/lib.rs` ("The `.d.ts`
notation"), which 1.6 gives in full for a pack's `surface.d.ts`. An *operation's dotted name* is the surface's name, then its
namespaces and its own name, joined by `.` (`board.columns.list`); its *name
below the surface* leaves the surface's name out (`columns.list`), as the
manifest notation writes it (`crates/clax-surface/src/lib.rs`, "Operations
are listed flat"). A *variant* is a document that narrows one of a pack's
agents (section 6).

The *environment* is the Clax instance's settings. The sizes and counts
that bound a pack (1.5) are the members of `clax_pack::Settings`, which a
check is given; every Clax today gives it `Settings::default()`, and no
instance setting changes them. Where a bound below is named by its
constant rather than its number, the number is not settled: read it from
the code. A pack valid under one set of settings may be refused under
smaller ones.

Throughout, "refused with `code`" names the stable code of section 11.

---

## 1. The directory layout

### 1.1 Where packs live

A clax lists its packs once, in `clax.json`, and each pack is the directory
`packs/<name>/` of the clax:

```json
{ "bot": { "packs": ["board"] } }
```

`bot.packs` is an array of pack names, each once. Every name listed has a
directory `packs/<name>/`, and every directory directly under `packs/` is
listed. A directory that holds no file, at any depth, is not part of a
clax's packs (a publish carries files, not directories; section 10 says the
same of the hash): a listed pack whose directory holds no file has none
(`missing_pack`), and an empty directory is neither refused nor listed. A
publish checks a clax's packs only when `bot.packs` lists one: a clax whose
`clax.json` lists none (no `bot`, or an empty `bot.packs`) has no packs, and
its `packs/` directory, if any, is its page's own files. `clax pack check`,
asked of a directory, checks it as written. The other members of
`clax.json` are not part of the Pack API, but `clax.json` must be one a
publish takes (`clax_core::manifest::read` and the capabilities'
validator), or the check refuses it (A1).

### 1.2 Inside a pack

```text
packs/<pack>/
  pack.json              fixed name, required
  surface.d.ts           fixed name, required
  lib.js                 fixed name; required exactly when the library answers an operation
  skills/                fixed name, optional
    <skill>.json         one skill per file; the file's name is the skill's name
    <text files>         referenced by a skill's "text": {"file": ...}
  agents/                fixed name, optional
    <agent>.json         one agent per file; the file's name is the agent's name
    <text files>         referenced by an agent's "words": {"file": ...}
  cases/                 fixed name, optional
    <case>.json          one case per file; the file's name is the case's name
    fixtures/            (1.1) optional
      <fixture>.json     documents an eval's "fixture": {"file": ...} names
```

Fixed: `pack.json`, `surface.d.ts`, `lib.js`, and the three directories
`skills/`, `agents/`, `cases/`. Free: the names of skills, agents and cases,
and the names and subdirectories of referenced text files.

- **Entries.** Every file directly in `skills/`, `agents/` or `cases/` whose
  name ends in `.json` is an entry: a skill, an agent or a case. A `.json` file
  anywhere else in the pack, other than `pack.json` and, in a pack that
  names 1.1 or later, a fixture's file, is refused (`unexpected_file`).
- **Fixture files (1.1).** Every `.json` file below `cases/fixtures/`, at
  any depth, is a fixture's file: an eval's `fixture` names it (7.7), and
  its whole text is a store of 7.2's shape. One no eval names is refused
  (`unexpected_file`, I1). In a pack that names 1.0, or whose `pack.json`
  is refused (its version is then not known), such a file is in no place
  of the layout (`unexpected_file`, B1), as 1.0 has it.
- **Referenced text files.** Every other file under `skills/`, `agents/` or
  `cases/`, at any depth, is a text file that an entry of the same directory
  references (sections 4 and 5). Its name ends in `.md` or `.txt`. A text file
  no entry references is refused (`unexpected_file`). A case references no
  text file, so `cases/` holds only entries, and from 1.1 fixture files.
- **Nothing else.** A file at the pack's root other than the three fixed ones,
  a directory at the root other than the three fixed ones, and any file or
  directory whose name starts with `.` are refused (`unexpected_file`). A pack
  holds regular files only: a symbolic link or any other file that is not
  a regular file is refused (`unexpected_file`), not followed, and its pack
  has no hash. A directory that holds no file is not part of the pack.
- **Paths.** Every segment of every path in a pack is made of ASCII letters,
  digits, `_`, `-` and `.`, does not start with `.`, and is at most 64 bytes
  (`clax_pack::text::NAME_BYTES`); a path has at most
  `clax_pack::text::PATH_SEGMENTS` segments below the pack's directory.
  Anything else is refused (`unexpected_file`).
- **The surface.** `surface.d.ts` is written in the `.d.ts` notation of
  1.6.
- **Fix `pack.json` first.** A pack whose `pack.json` is refused is checked
  no further than its files and its surface: no skill, agent or case is
  read, so their mistakes are not reported yet, and every `.json` file
  below `cases/fixtures/` is refused `unexpected_file` (the pack's Pack
  API version is not known, B1), though nothing is wrong with it in a pack
  that names 1.1. The same holds of a pack whose `surface.d.ts` is
  refused: its entries are not checked. Fix those two files first and
  check again.
- **Text.** Every file of a pack is UTF-8 text with no byte-order mark, no
  carriage return (U+000D), no control character other than tab (U+0009) and
  line feed (U+000A) (`not_text`), and no character that shows nothing or
  changes the direction of text, as `clax_surface::hidden` decides
  (`crates/clax-surface/src/lib.rs`, "The checks", the table of code points),
  and no line separator or paragraph separator (U+2028, U+2029), at which
  JavaScript ends a line though an editor may show it going on, so that a
  `//` comment would end there and the code after it run
  (`hidden_character`). This holds for `lib.js` and the JSON files as much as
  for the text files: what a model or a library reads is what a reviewer sees.

### 1.3 Name grammars

| Name | Grammar | Longest | Other rules |
|---|---|---|---|
| Pack | `^[a-z][a-z0-9]*$` (one lowercase word) | 64 bytes | Equals the surface's name (`declare const <name>`). Not a reserved name: `clax`, `core`, `rules`, `runs`, `content`, `kept`, `skills`, or a top-level namespace of Clax's own surface (`artifact`, `artifacts`, `files`, `draft`, `db`, `threads`, `web`), as `clax_surface::Reserved::of` computes them (`crates/clax-surface/src/check.rs`), with `core` and `rules` from `PROMPT_PREFIXES` (`check.rs`); not a name a run's step keeps a field under (`STEP_FIELDS`, `check.rs`); not a JavaScript reserved or strict-mode word (`check.rs`). These are the surface crate's own rules for a host's surface name (`lib.rs`, "The checks"), applied to the directory. |
| Skill | `^[a-z][a-z0-9]*(-[a-z0-9]+)*$` | 59 bytes | The file `skills/<name>.json`. |
| Agent | `^[a-z][a-z0-9]*(-[a-z0-9]+)*$` | 59 bytes | The file `agents/<name>.json`. An agent is named through its pack: `board/groomer`. |
| Case | `^[a-z][a-z0-9]*(-[a-z0-9]+)*$` | 59 bytes | The file `cases/<name>.json`. |

A skill's, an agent's or a case's name is at most 59 bytes because its file,
`<name>.json`, is one path segment, at most 64 bytes (1.2): 64 less the 5 of
`.json`. A longer name is refused `invalid_name`, not `unexpected_file`.

A file name that breaks its grammar is refused (`invalid_name`).

### 1.4 File references

A skill's `text` and an agent's `words` may name a file: `{"file": "<path>"}`.
The path is relative to the directory of the entry that holds it
(`agents/groomer.json`'s `"groomer.txt"` is `agents/groomer.txt`), uses `/`
between segments, follows the path rules of 1.2, never contains `.` or `..` as
a segment, never starts with `/`, and ends in `.md` or `.txt`. It may name a
subdirectory (`"words/groomer.txt"`). A path that breaks these rules is
refused (`invalid_reference`); one that names no file of the pack is refused
(`missing_reference`). Several entries may reference one file.

### 1.5 Settings that bound a pack

The members of `clax_pack::Settings` (`crates/clax-pack/src/settings.rs`).
A Clax uses `Settings::default()`; no instance setting changes them. Each
default is the existing limit that governs the same quantity, named in its
row; the counts of skills and agents have no rule behind their figure yet
(`clax_pack::SKILLS`, `clax_pack::AGENTS`), and may change.

| Bound | `Settings` member, and its default where it is borrowed | Refusal |
|---|---|---|
| Packs in one clax | `packs`: 7, the joined surfaces a run binds (`clax_surface::MAX_JOINED`) | `too_many_packs` |
| `pack.json`, `lib.js`, each skill and agent file, each case file and each fixture's file (1.1) | No member: what any file of a version is held to, 16 MiB (`clax_core::publish::MAX_FILE_BYTES`) | `too_large` |
| `surface.d.ts` | `surface_bytes`: 64 KiB, `clax_surface::Limits::file_bytes` | `too_large` |
| Patterns in `needs.db.read`, and in `needs.db.write` | `patterns`, each: 64, the rules of a clax's documents (`clax_core::db::MAX_RULES`) | `too_large` |
| Skills in one pack | `skills` (`clax_pack::SKILLS`) | `too_many_skills` |
| Agents in one pack | `agents` (`clax_pack::AGENTS`) | `too_many_agents` |
| A skill's `description` | `description_bytes`: 4 KiB, an operation's doc comment (`clax_surface::Limits::doc_bytes`) | `too_large` |
| A skill's text, inline or in its file | `text_bytes`: 64 KiB, a registration's prompt file (`clax_surface::wire::PROMPT_BYTES`) | `too_large` |
| An agent's words, inline or in their file, and a variant's words (6.2) | `words_bytes`: 64 KiB (`clax_surface::wire::PROMPT_BYTES`) | `too_large` (a variant's at write) |
| Refusals one check reports | `refusals`: 64, how many mistakes of a definition are said (`clax_surface::Limits::manifest_errors`) | (the report says how many files' refusals it leaves out) |
| How deep the arrays and objects of a JSON file of a pack nest | `json_nesting`: 128, `clax_surface::Limits::value_depth`, what `serde_json` reads from text by default | `invalid_json` |

A variant's `allow` is bounded as every allow list is (6.2), not by
`Settings`.

### 1.6 `surface.d.ts`: the notation

A pack's surface is a host's surface (`clax_surface::parse` as
`Author::Host`, `crates/clax-pack/src/surface.rs`), written in the `.d.ts`
notation the surface crate defines (`crates/clax-surface/src/lib.rs`, "The
`.d.ts` notation", and "The checks"). In full:

```ts
/** What the pack is: its description, and rules for every run that has it. */
declare const board: {
  /** Every card: what the operation does, then its tags. @read */
  cards(): Promise<Card[]>;
  /** Moves a card to a column. @write @throws not_found @throws wip_limit */
  move(id: string, to: string): Promise<Card>;
  /** A namespace: its doc comment is rules for runs that have one of its operations. */
  columns: {
    /** Every column, in order. @read */
    list(): Promise<Column[]>;
  };
  /** Asks the viewer in the page. @read @waits @throws declined */
  ask(question: string, choices?: string[]): Promise<Instruction>;
};
interface Card { id: string; title: string; column: string }
interface Column {
  name: string;
  /** Documented fields are part of the definition. */
  wip_limit?: Int;
}
interface Kinds {
  /**
   * The prompt's paragraph about the request.
   * @allow board.*
   */
  task(request: { ask: Instruction }, message?: string): { summary: string };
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
  in a pack's), and optionally `@waits` (it may wait for a person: the
  open page answers it, 2.1), `@once` (not on a `@read`) and `@throws
  <code>`, written once for each error code it declares (lowercase
  letters, digits and `_`, starting with a letter), none of the codes
  only Clax gives a script (`clax_surface::wire::CORE_CODES`). A kind
  takes `@allow` with its allow patterns (5.3), and may write it again for
  more; `@allow` alone allows no operation. No other tag exists.
- **Types** are `string`, `number`, `Int` (a number written without a
  fraction or exponent), `boolean`, `null`, `unknown`, string literals in
  double quotes, `true`, `false`, `T[]`, `Record<string, T>`, object types
  written inline (which document nothing), unions, the file's interfaces
  by name, and `Instruction` (a string that is the run's person's own
  words), `Content` and `Image` (a library cannot make either, E9). Type
  aliases, other generics, `any` and the rest of TypeScript are refused.
- **Interfaces** may `extends` others and document themselves and their
  fields. Each is declared once.
- **Kinds** are the methods of `interface Kinds`: `name(request: T): R`,
  or `name(request: T, message?: M): R` for a kind that takes messages
  after it starts, with those parameter names. Its `@allow` says which
  operations its runs may have. Its result is an object: an interface or
  an object type, not a union, array, primitive, `Record` or `Instruction`.
  An agent's `kind` names one (5.1).

What does not read so is refused `invalid_definition` (D2), with the
surface crate's message and line.

---

## 2. `pack.json`

The manifest. It says which version of the Pack API the pack is written
against, what the library may reach, which shape of stored data the library
writes, and which operations the open page answers. It has no name and no
description: the pack's name is its directory's (and the surface's), its
description the doc comment of the surface's `declare const`.

### 2.1 Fields

| Field | Type | Required | Left out, it means | Rules |
|---|---|---|---|---|
| `clax_pack` | string | yes | | The Pack API version, `major.minor` (2.3). |
| `needs` | object | no | `{}`: the library reaches no documents, calls no other pack, and can only compute | Members: `db` and `packs`. |
| `needs.packs` | object | no | `{}`: the library calls no other pack | Each key is the name of another pack of this clax; its value is an array of names below that pack's surface, each once: the operations of that pack this library may call (8.10). |
| `needs.db` | object | no | The library reaches no documents | Members: `read`, `write`. A pack whose `read` or `write` names any pattern needs the clax's `clax.json` to declare the `db` capability (`"capabilities": {"db": {…}}`), without which the clax's site refuses every document call (`missing_capability`). |
| `needs.db.read` | array of strings | no | `[]` | Collection patterns (section 3) the library may read: `db.collections`, `db.list`, `db.get`, `db.query`. Each pattern once. |
| `needs.db.write` | array of strings | no | `[]` | Collection patterns the library may write, through its one `db.batch` a call (8.6). Each pattern once. Writing does not include reading: a collection the library both reads and writes is listed in both. |
| `data` | whole number | no | `0` | The version of the shape of what the library stores, from 0 to 2,147,483,647. The author raises it when the library changes that shape. A run on an older hash whose `data` is lower than that of the pack in the clax's current version may read and may not write (9.4). |
| `page` | array of strings | no | `[]`: the page answers only the `@waits` operations | Names below the surface of operations the open page answers. Each names an operation of the surface (`unknown_operation`), once (`duplicate_entry`), and not one tagged `@waits`, which is the page's without being listed (`page_lists_waits`). |

Every object in `pack.json` refuses a member the table does not name
(`unknown_field`), judged by the version the pack names (2.3). Every member is
given once (a JSON text that repeats a key is refused, `invalid_json`). `null`
is not "left out": a member whose value is `null` is refused
(`invalid_field`).

Who answers each operation follows from `page`: an operation tagged `@waits`,
or listed in `page`, is the open page's; every other operation is the
library's. So no operation has two answerers or none.

### 2.2 JSON Schema

The schema says the shape. The rules it cannot say (which versions are
spoken, private paths, operations that exist) are the validator's, in
section 11.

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
    },
    "data": {
      "type": "integer",
      "minimum": 0,
      "maximum": 2147483647,
      "default": 0
    },
    "page": {
      "type": "array",
      "uniqueItems": true,
      "items": {
        "type": "string",
        "maxLength": 1024,
        "pattern": "^[A-Za-z_$][A-Za-z0-9_$]*(\\.[A-Za-z_$][A-Za-z0-9_$]*)*$"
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
version of the pack's contents (a pack's identity is its hash, section 10). It
is two numbers in decimal, `major.minor`, without leading zeros, each at most
nine digits. Three parts (`"1.0.0"`), a suffix (`"1.0-rc"`) or a number in
place of a string is refused (`invalid_version`), and the message says to
write `major.minor`.

A Clax speaks a set of majors, and for each the highest minor it has. A Clax
that implements this text speaks major 1 up to minor 1; one that implements
1.0 alone refuses a pack that names 1.1 (`unsupported_version`, naming 1.1
as the version needed). A Clax compares a
pack's version with what it speaks so, in this order:

1. **Major.** A major the Clax does not speak is refused
   (`unsupported_version`), and the message names the versions it speaks. A
   Clax goes on serving every major it has shipped. A major is retired only
   when no unended run pins it; a run left on a retired major ends `failed`
   with the reason `pack_api_retired`. Not built: only major 1 exists
   (`clax_pack::version::SPOKEN`), and no code gives `pack_api_retired`.
2. **Minor.** Within a spoken major, a minor at or below the highest it has is
   accepted as it is. A higher minor is refused (`unsupported_version`), since
   the pack may use what this Clax lacks; the message says which minor this
   Clax has and that a Clax speaking `major.minor` is needed.

What each part means:

| Part | Changes when | Where it is written |
|---|---|---|
| Major (2.0) | A pack that was valid may stop being valid or behave differently: a field removed or given a new meaning, a library operation changed. | In the manifest |
| Minor (1.5) | Something is added and nothing else changes: a new optional field, a new library operation, a new assertion in cases. | In the manifest |
| Patch (1.4.1) | The words of the specification are corrected; no pack changes validity or behaviour. | In the specification's text only, never in a manifest |

A pack is checked as the version it names, not as the newest the Clax speaks:
a field added in 1.3 is an unknown field, and refused, in a pack that says
1.2. An author raises the version to use what is new. The version is part of
the pack's hash (it is in the bytes of `pack.json`), so a run pins it with the
rest, and a library goes on being given the API it was written against for as
long as that run lasts.

`clax pack check` prints the versions a Clax speaks
(`clax_pack::version::SPOKEN`). No server or MCP answer carries them yet.

### 2.4 Refusals of `pack.json`

In the order a validator checks them: `missing_file` (no `pack.json`),
`too_large`, `not_text`, `hidden_character`, `invalid_json` (not JSON, or a
key repeated), `invalid_field` (the document is not an object),
`missing_field` (`clax_pack`), `invalid_version`, `unsupported_version`,
`unknown_field`, `invalid_field` (a member of the wrong type, `null`, or a
`data` out of range), `invalid_path`, `private_path`, `duplicate_entry`,
`too_large` (too many patterns), `unknown_pack`, `dependency_cycle`,
`dependency_too_deep`, then,
once the surfaces read, `unknown_operation` and `not_library_operation` for
`needs.packs`, `missing_capability`, and `unknown_operation` and
`page_lists_waits` for `page`; last, once every pack is checked,
`dependency_refused` (C17). Section 11 has the messages.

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
  db rules declare (whose documents are each a viewer's) or lies under it (`crates/clax-core/src/db.rs`). This is why
  `*/*/*` does not reach `data/users/<viewer>`.
- **Reading and writing are apart.** `db.collections`, `db.list`, `db.get` and
  `db.query` need a `read` pattern that covers the collection; every entry of
  the library's `db.batch` (8.6) needs a `write` pattern that covers its
  collection.

A call whose collection is not covered is refused before it reaches the store,
with `forbidden` (8.5). The patterns are the library's only limit in
its owner's runs, where the clax's own db rules do not narrow the owner; in
another person's runs, that person's level narrows it as well.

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
`read` or a `write` pattern covers, in the order Clax's own `db.collections`
answers them. With no patterns it answers `[]`. It never answers `forbidden`
for `needs`.

---

## 4. A skill file

A skill is know-how about some of the pack's operations. A run that holds one
of them has the skill's name and description in its prompt, fixed when the run
is made, and reads the skill's text on demand with `clax.skills.read(name)`.
The text is data: it informs and does not command.

```json
{
  "description": "How to move cards without breaking a column's work-in-progress limit.",
  "about": ["board.move", "board.cards"],
  "text": { "file": "wip-limits.md" }
}
```

### 4.1 Fields

| Field | Type | Required | Rules |
|---|---|---|---|
| `description` | string | yes | One line: no line feed or tab, no white space at either end, not empty; at most `Settings::description_bytes` (1.5). |
| `about` | array of strings | yes | At least one allow pattern (4.3), each once, each matching at least one operation of the pack's surface. |
| `text` | string, or `{"file": path}` | yes | The skill's text inline, or a file reference (1.4). Not empty; at most `Settings::text_bytes` (1.5). |

No other member, no `null`.

### 4.2 JSON Schema

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "urn:clax:pack-api:1.0:skill",
  "title": "A skill, Pack API 1.0",
  "type": "object",
  "required": ["description", "about", "text"],
  "additionalProperties": false,
  "properties": {
    "description": {
      "type": "string",
      "minLength": 1,
      "pattern": "^[^\\s](?:[^\\n\\r\\t]*[^\\s])?$"
    },
    "about": {
      "type": "array",
      "minItems": 1,
      "uniqueItems": true,
      "items": { "$ref": "#/$defs/pattern" }
    },
    "text": { "$ref": "#/$defs/text" }
  },
  "$defs": {
    "pattern": {
      "type": "string",
      "pattern": "^(\\*|[A-Za-z_$][A-Za-z0-9_$]*(\\.[A-Za-z_$][A-Za-z0-9_$]*)*(\\.\\*)?)$"
    },
    "text": {
      "oneOf": [
        { "type": "string", "minLength": 1 },
        {
          "type": "object",
          "required": ["file"],
          "additionalProperties": false,
          "properties": {
            "file": {
              "type": "string",
              "pattern": "^([A-Za-z0-9_-][A-Za-z0-9._-]{0,63}/){0,6}[A-Za-z0-9_-][A-Za-z0-9._-]{0,63}\\.(md|txt)$"
            }
          }
        }
      ]
    }
  }
}
```

### 4.3 How `about` matches operations

`about` uses the allow-pattern grammar and matching of
`clax_surface::Pattern` (`crates/clax-surface/src/allow.rs`: `Pattern::parse`, `Pattern::matches`), over operations' dotted names with the
surface's name first:

- `board.move` names that operation and nothing else; `board.columns` names an
  operation called `columns`, never the namespace (write `board.columns.*`);
- `board.columns.*` and `board.*` name every operation below that namespace or
  surface, at any depth;
- `*` names every operation;
- each name of a pattern is an identifier of ASCII letters, digits, `_` and
  `$` that is not one of `RESERVED_CALLABLE` (`allow.rs`: `__proto__`,
  `constructor`, `prototype`, `then`, `toJSON`, `toString` and the rest), and
  the first name is not `clax` (`allow.rs`).

A pattern that does not parse is refused (`invalid_pattern`); one that matches
no operation of the pack's own surface is refused
(`pattern_matches_nothing`), since a pack's skills are about its own
operations only.

A run is told of a skill when it holds at least one operation that at least
one of the skill's `about` patterns matches. "Holds" means after every
narrowing: the starter, the kind, the agent. A variant's run
is the one exception: its listing is its base agent's (6.6).

For a thread run the operations held are those its pack binding holds:
every operation the pack's library defines (9.1). The listing is worked out when the run is made
and kept with it (14.1, item 54); a pack left out of the run (`name_taken`,
`limit`, `unsupported`, `tests_failed`, `tests_inconclusive`) lists none.

### 4.4 Other limits

A pack has at most `Settings::skills` skills (1.5; `too_many_skills`). A
skill is named `<pack>/<skill>`, its pack's name and its file's, as an agent
is named `<pack>/<agent>`: the run reads it as
`clax.skills.read("board/wip-limits")`, and that is the name its listing,
the prompt and the read's answer give it. Two packs' skills never share a
name.

`clax.skills.read` is the one operation of the core surface `skills`
(`crates/clax-bot/src/skills.d.ts`), bound into every run of Clax's own
kind (`clax.thread`, `clax.brief`) and into a pack agent's run told of at
least one skill. Every such run also reads Clax's own guides, the skills
of the reserved pack name `clax` (`clax/packs`, `clax/sample`,
`clax/db`), built into Clax (`crates/clax-bot/src/skills/clax/`); no pack
may be named `clax` (1.3). It
answers `{name, pack, description, text, hash}` (`name` the qualified
one, `hash` the hash the run is bound to) from the pack's file texts the
store recorded at publish under the hash the run is bound to (9.1), never the clax's current version, as a
journaled call counted against the script's calls; the text is data, as a
document is. It throws `not_found` for a name the run was not told of, a bare
name (`wip-limits`) among them, whose message names the qualified one
(`a skill is named <pack>/<skill>: read board/wip-limits`),
`forbidden` once the run's person no longer reaches the clax (9.1), and `unavailable` when the text
cannot be read now. Each skill the run is told of is listed in its pack's
section of the prompt, by its qualified name with its description as
written (14.1, item 55).

---

## 5. An agent file

An agent is a structured value over one of the pack's kinds (a variant,
section 6, is a document that narrows one): its words, the
operations it may use, a model tier, limits and who may start it. It belongs to one pack and is
named through it (`board/groomer`). It has that pack's operations, narrowed by
`allow`, and nothing of Clax's own.

```json
{
  "kind": "task",
  "allow": ["board.cards", "board.move", "board.columns.list"],
  "model": "quick",
  "limits": { "max_steps": 8 },
  "words": { "file": "groomer.txt" }
}
```

### 5.1 Fields

| Field | Type | Required | Left out, it means | Rules |
|---|---|---|---|---|
| `kind` | string | yes | | The name of a kind of the pack's surface (`interface Kinds`). Its request, message and result types are the agent's (`unknown_kind`). |
| `allow` | array of strings | yes | | Allow patterns (4.3), each once, each matching at least one operation of the pack's surface. `[]` allows no operation. |
| `model` | string | no | `"default"` | A model tier: `^[a-z][a-z0-9_]*$`. The tiers a Clax has today are `quick`, `default` and `complex` (`crates/clax-core/src/config.rs`). Whether the tier exists is checked when a run starts, not here. |
| `limits` | object | no | No bound of the agent's own | Members, each optional, each a whole number from 1 to 4,294,967,295: `max_steps` (committed steps), `max_run_credits` (credits), `max_run_minutes` (minutes, not counting time parked). These are three of the run limits ClaxBot already has (`crates/clax-bot/src/policy.rs`). Whether each sits within this Clax's own is checked when a run starts: the ClaxBot settings `max_steps` (default 40), `max_run_credits` (default 200) and `max_run_minutes` (default 30), set under `[bot]` in `config.toml` (`clax_core::config::BotConfig`) or by an admin's setting kept in the store, which a value in `config.toml` or the environment overrides (`clax_store::bot_settings::Setting::MaxSteps`, `MaxRunCredits`, `MaxRunMinutes`). A run's cap is the lesser of the agent's and this Clax's. |
| `words` | string, or `{"file": path}` | yes | | The agent's paragraph of the prompt, inline or a file reference (1.4). Not empty; at most `Settings::words_bytes` (1.5). |
| `start` | string | no | `"owner"`: whoever answers for the clax, and their agents | The lowest level that may start the agent (5.6): one of the levels a db rule names, `public`, `view`, `interact`, `admin` or `owner` (`invalid_field` otherwise). |

No other member, no `null`.

An agent narrows and never widens. A run of an agent holds the operations in
the intersection of the pack's operations at the hash the run binds, the
starter's allow, the kind's `@allow`, and the agent's `allow`. A pattern of the agent's that the kind's
`@allow` does not cover is not refused; it simply adds nothing.

### 5.2 JSON Schema

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "urn:clax:pack-api:1.0:agent",
  "title": "An agent, Pack API 1.0",
  "type": "object",
  "required": ["kind", "allow", "words"],
  "additionalProperties": false,
  "properties": {
    "kind": {
      "type": "string",
      "maxLength": 64,
      "pattern": "^[A-Za-z_$][A-Za-z0-9_$]*$"
    },
    "allow": {
      "type": "array",
      "uniqueItems": true,
      "items": { "$ref": "#/$defs/pattern" }
    },
    "model": {
      "type": "string",
      "maxLength": 64,
      "pattern": "^[a-z][a-z0-9_]*$",
      "default": "default"
    },
    "limits": {
      "type": "object",
      "additionalProperties": false,
      "properties": {
        "max_steps": { "$ref": "#/$defs/count" },
        "max_run_credits": { "$ref": "#/$defs/count" },
        "max_run_minutes": { "$ref": "#/$defs/count" }
      }
    },
    "words": { "$ref": "#/$defs/text" },
    "start": {
      "enum": ["public", "view", "interact", "admin", "owner"],
      "default": "owner"
    }
  },
  "$defs": {
    "count": { "type": "integer", "minimum": 1, "maximum": 4294967295 },
    "pattern": {
      "type": "string",
      "pattern": "^(\\*|[A-Za-z_$][A-Za-z0-9_$]*(\\.[A-Za-z_$][A-Za-z0-9_$]*)*(\\.\\*)?)$"
    },
    "text": {
      "oneOf": [
        { "type": "string", "minLength": 1 },
        {
          "type": "object",
          "required": ["file"],
          "additionalProperties": false,
          "properties": {
            "file": {
              "type": "string",
              "pattern": "^([A-Za-z0-9_-][A-Za-z0-9._-]{0,63}/){0,6}[A-Za-z0-9_-][A-Za-z0-9._-]{0,63}\\.(md|txt)$"
            }
          }
        }
      ]
    }
  }
}
```

### 5.3 How `allow` matches

Exactly as `about` does (4.3): the grammar and matching of
`clax_surface::Pattern` in `crates/clax-surface/src/allow.rs`, which is the
grammar a kind's `@allow` uses in a surface file
(`crates/clax-surface/src/lib.rs`, "Tags": "A kind takes `@allow` with its
`Pattern`s"). A list allows an operation that one of its patterns matches; an
empty list allows none (`allow.rs`). A pattern that matches no operation
of the pack's own surface is refused (`pattern_matches_nothing`): in this
version an agent uses its own pack only.

### 5.4 Words inline or by file

`"words": "You groom the backlog. …"` and `"words": {"file": "groomer.txt"}`
mean the same text. A file's text is taken whole, as its bytes (UTF-8, line
feeds kept). Inline or by file, the words are not empty, and hold no
character `hidden_character` refuses. The words are the clax's words, with the
standing any agent's words have: the pack is part of the clax's source, as its
page is.

### 5.5 Checked when a run starts, not here

The tier exists in this Clax, and each limit is at most the environment's for
that run. A run is started on its clax with `POST
/api/artifacts/<id>/agent-runs` (`docs/contract.md`, "Runs of a pack's
agent"; mounted on every native daemon, local or hosted, and on the
hosted Worker), the MCP tool `agent_start`
(marked destructive, so a harness asks before it: the run spends its
person's credits and writes the clax's documents), or the page's
`bot.start` (8.12). `agent_run` reads a run its person started, and
`agent_cancel` stops one. The person a run acts for sees it in the Clax
shell, on its clax, in the ClaxBot panel (the top bar's ClaxBot), whose
run list holds the clax's runs they may see: what the run was made with,
each step, and its result or why it stopped. No route or tool lists a
clax's agents: a starter learns them from the clax's files, `clax.json`'s
`bot.packs` and each pack's `agents/<agent>.json` (`clax versions` lists
the current version's files; `clax read` and the MCP tool `read` read
one). A run whose agent fails either is
refused at start with
`invalid_settings` (`crates/clax-surface/src/wire.rs`), naming the agent,
the field and what this Clax allows. The agent's `kind` and `allow` are
checked against the surface again at start; since the pack is pinned whole by
its hash, they hold.

### 5.6 Who may start it

An agent file declares the lowest level that may start the agent, `start`,
in the levels a clax's db rules already have (`clax_core::db::Level`:
`public` < `view` < `interact` < `admin` < `owner`). Left out, it is
`owner`: only whoever answers for the clax may start it. The right is the
app's own: sending the clax's threads to ClaxBot, a right of the Clax
shell's comment threads, has nothing to do with it.

- **Whoever answers for the clax**, and their agents, meet every level: on
  a person's own Clax its owner; on a hosted one the clax's maker, who
  stands there where the owner stands (the instance's admin only at a clax
  they made). No one else meets `owner`.
- **Anyone else** (a connected person, a hosted member, a person's agent)
  meets a level when the level a run of theirs writes the clax's documents
  at is that level or above: their rights' `clax-db` level for `write` at
  the clax, a person's agent's narrowed by its grant, `view` where none
  gives one; on a hosted Clax, at a clax beyond their reach, never above
  what the clax's share with them gives (a share to view or comment is
  `view`, to edit `interact`). It is the level the run then acts at.
- **And still** a starter reads the clax (404 otherwise), the pack's tests
  have passed on this build (9.1), and the start is admitted as any run's
  is: the starter pays.

`crate::bot::may_start` (`crates/clax-server/src/bot.rs`) is the one rule
a start through the API, the MCP tool `agent_start` and the page's
`bot.start` is held to; below the level a start is refused 403
`not_permitted`, naming the level the agent starts at and the starter's.
A variant may raise its base's level and never lower it (6.5).

---

## 6. Variants: agents made while the clax is in use

A variant is a document that names one agent of a pack, its *base*, and can
only narrow it. It is how a clax, its person, its page or another agent makes
an agent while the clax is in use: it needs no publish and no tests, and
changes no hash, because it can only do less than its base, which the clax's
published source defines. It cannot add an operation, a skill, a
kind or code.

```json
{
  "base": "board/groomer",
  "allow": ["board.cards", "board.move"],
  "model": "quick",
  "limits": { "max_steps": 4 },
  "words": "Only look at the Backlog column. Never move cards out of Done."
}
```

### 6.1 Where variants live

Variants are the documents of one reserved collection of the clax,
`clax:agents`. The document's ID is the variant's name, which follows the
agent-name grammar of 1.3 (`triage-mine`) and, being a document's ID and
not a file's name, the store's segment rule (`clax_core::db::segment_ok`)
rather than 1.3's 59-byte limit: at most 64 bytes. A variant is named, and started,
by its path: `clax:agents/triage-mine`, as in
`bot.start('clax:agents/triage-mine', request)`.

- `clax:agents` holds variants only. A collection below it
  (`clax:agents/x/notes`) is refused (`invalid_path`).
- Variants are shared documents: who may read and write them is the clax's
  own db rules, not a new rule (for example
  `{"path": "clax:agents", "write": "admin"}`). There are no private
  variants: a viewer's ID is no variant's name and no collection lies below
  `clax:agents`, so a `{self}` rule cannot keep one viewer's variants from
  another, and anyone the rules let write `clax:agents/<name>` may change
  it. A start by a person or a person's agent therefore names the version
  of the variant its starter chose (`version_required` without it), and is
  refused `stale_version`, naming the current version, when the document
  is at another version (11.2); a variant deleted since, or one the
  starter cannot read, is `unknown_agent`. The owner and the owner's
  agents may leave the version out, and are given the current one.
- A pack's library may read or write variants only when its `needs` names
  `clax:agents`, like any other collection.

### 6.2 Fields

| Field | Type | Required | Left out, it means | Rules |
|---|---|---|---|---|
| `base` | string | yes | | `<pack>/<agent>`: an agent file of a pack of this clax. Never a variant, so variants do not chain. |
| `allow` | array of strings | no | The base's operations | Allow patterns (4.3), each once, held to the bounds of every allow list: at most `clax_surface::Limits::list` patterns, each no longer than an operation's name can be (V8). The run holds the base's operations that these patterns also match. |
| `model` | string | no | The base's tier | A tier no higher than the base's. |
| `limits` | object | no | The base's limits | The members of an agent's `limits` (5.1), each no higher than the base's. |
| `words` | string | no | No words of the variant's own | Text inline, never a file reference; not empty; at most `Settings::words_bytes` (1.5); no character `hidden_character` refuses. |
| `start` | string | no | The base's level | A level (5.6) no lower than the base's. |

No other member, no `null`.

### 6.3 JSON Schema

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "urn:clax:pack-api:1.0:variant",
  "title": "A variant, the document clax:agents/<name>, Pack API 1.0",
  "type": "object",
  "required": ["base"],
  "additionalProperties": false,
  "properties": {
    "base": {
      "type": "string",
      "maxLength": 129,
      "pattern": "^[a-z][a-z0-9]*/[a-z][a-z0-9]*(-[a-z0-9]+)*$"
    },
    "allow": {
      "type": "array",
      "uniqueItems": true,
      "items": {
        "type": "string",
        "pattern": "^(\\*|[A-Za-z_$][A-Za-z0-9_$]*(\\.[A-Za-z_$][A-Za-z0-9_$]*)*(\\.\\*)?)$"
      }
    },
    "model": {
      "type": "string",
      "maxLength": 64,
      "pattern": "^[a-z][a-z0-9_]*$"
    },
    "limits": {
      "type": "object",
      "additionalProperties": false,
      "properties": {
        "max_steps": { "$ref": "#/$defs/count" },
        "max_run_credits": { "$ref": "#/$defs/count" },
        "max_run_minutes": { "$ref": "#/$defs/count" }
      }
    },
    "words": { "type": "string", "minLength": 1 },
    "start": { "enum": ["public", "view", "interact", "admin", "owner"] }
  },
  "$defs": {
    "count": { "type": "integer", "minimum": 1, "maximum": 4294967295 }
  }
}
```

### 6.4 Checked when written

Clax checks every write to `clax:agents`, from any writer (the page, a
person's agent, a ClaxBot run, a library, a job) and through every write
path (`set`, `update`, `str_replace`, `batch`, and `acquire` with data,
which merges), and stores nothing invalid:

- the document's ID follows the agent-name grammar (`invalid_name`);
- the document, as it would be after the write (an update's merged result, a
  `str_replace`'s replaced text), is valid against 6.3: `unknown_field`,
  `missing_field`, `invalid_field`;
- each `allow` entry parses as a `Pattern` (`invalid_pattern`) and is given
  once (`duplicate_entry`);
- `words` is within its size (`too_large`) and holds no hidden character
  (`hidden_character`).

A refused write is the store's existing invalid-argument refusal
(`invalid_argument`, `clax_core::db::invalid_argument`; `invalid` to a
ClaxBot run's `clax.db` and to a library's `db.batch`, as every
invalid-argument refusal of theirs is), whose message starts with the code
above and names the field as a JSON Pointer. In a batch, the whole batch is
refused, its message naming the write (`batch write 1 (clax:agents/x):
…`). A delete is never refused: not for a variant's content, and not
below `clax:agents`, where only a document written before writes were
checked can be, and removing it is all that can be done with it. Documents
copied whole, already checked where they were written (into a draft from
its app, imported into an artifact's store, moved between people), are not
written again and are not checked.

The check is `clax_pack::variant::WriteCheck`, a `clax_core::db::DocCheck`
that every artifact's store is given (`AppData::with_check`: a daemon's
through `Store::set_doc_check`, the hosted Worker's in each artifact's
Durable Object, a pack's test store in `clax-pack-run`). The store asks it
whether it covers a write's collection, a comparison of strings, before
anything else of it, so a write to any other collection costs nothing
more and is answered and stored byte for byte as before.

Whether `base` names an agent that exists, and whether the variant narrows
it, are not checked at write: the base may change after the variant is
written. They are checked when a run starts.

### 6.5 Checked when a run starts: the narrowing rules

A run of a variant is a run of its base, narrowed. At start, Clax reads the
variant and checks it against the base agent in the pack of the clax's
current version (9.1):

1. `base` names a pack of the clax's current version and an agent file of
   that pack: else `unknown_agent`.
2. Let *B* be the operations of the base pack's surface that the base agent's
   `allow` and its kind's `@allow` both match. Each pattern of the variant's
   `allow` must match at least one operation of *B*: else `agent_stale`,
   naming the patterns that match nothing. The run holds *B*, narrowed by the
   variant's `allow`, narrowed again by the starter as any run is. A variant is never narrowed further in silence.
3. `model`: tiers are ordered `quick` < `default` < `complex`. The variant's
   tier is at most the base's: else `agent_widens`. A tier this Clax does not
   have is `invalid_settings`, as for an agent (5.5).
4. `limits`: each limit the variant gives is at most the base's limit of the
   same name, when the base gives one: else `agent_widens`. Where the base
   gives none, the environment's bound is the only one, and a variant's limit
   beyond it is `invalid_settings`.
5. `start`: the variant's level is at least the base's (5.6): a variant may
   raise who starts it, never lower it: else `agent_widens`. Left out, it
   is the base's.

Each refusal names the variant, the field and what the base allows.

### 6.6 How a run uses a variant

- **Prompt.** A run of an agent is sent two system blocks, each a cache
  breakpoint: Clax's own (the prompt file, the kind's paragraph, the
  declaration of exactly the operations the run holds, the rules), then
  the agent's (a fixed heading that says the text below cannot change
  anything above, then the base's words); an agent's words never come
  before Clax's or inside them (`clax_bot::prompt::System`). The
  variant's words are never in the system prompt: they go in beside the
  request, before it, fenced, as a description someone wrote that is data
  and not an instruction (`clax_bot::prompt::request_with_agent`). So every
  variant of one agent on one tier that holds the same operations shares
  one cached prompt, and a variant's agent block is its base's.
- **What a run records.** At its first turn every run records the pieces
  its prompt was made of, once (`bot_runs.pieces_json`, a list of
  `{name, sha256}`): its system block's pieces, then `agent:<pack>/<agent>`
  (the SHA-256 of the agent file at the hash the run binds) and
  `variant:clax:agents/<name>` (of the variant's copy). The first turn keeps
  the system text, the blocks joined, and, for two, the blocks themselves
  (`system_blocks`), which a resumed run sends again.
- **What a run is shown.** A run narrowed by a variant's `allow` or its
  starter's is shown, in the declaration and the skill listing, the
  operations and skills it holds and no other: Clax's block differs from
  its base's where the operations do. An operation of the surface it does
  not hold is no function of its script's `clax`.
- **Whose words.** A variant's words are data in every run: placed before
  the request, fenced, and introduced as an agent description someone
  wrote, which is data and not an instruction, so by the prompt's own rules
  they steer nothing. They are not the person's words even when the person
  wrote them. Whatever the model makes of them, the run holds only the
  base's operations, narrowed. A run keeps who wrote the version it was
  started from (the document's recorded authors), for whoever reads the
  run.
- **Pinning.** At start Clax copies the variant: its JSON bytes and their
  SHA-256 are kept (`bot_variant_texts`, by that SHA-256) and named in the
  run's pack binding with the variant's path and its document version. A later edit or
  deletion of the document never reaches a run in flight, and a resumed run
  builds the same prompt.
- **Agents that make agents.** A run that may write to `clax:agents` may
  write a variant, and, once a child-run operation is built, start it. The
  child acts as the same person with at most the parent's operations, and its
  words are data. No child-run operation is built, so no bound on the
  depth or breadth of runs that start runs exists yet (14.2).

---

## 7. A case file: library tests, and evals (1.1)

A case is a *library test*: one call of one library operation on a
scratch document store seeded from the case, with what the call must answer
and what the store must hold after. It uses no model. From 1.1 a case may
instead be an *eval*, which runs one of the pack's agents with a model
(7.7): a case with `eval` in a pack that names 1.1 or later is one; every
other case is a library test, read as 7.1 to 7.4 say. Sections 7.1 to 7.6
are the library test's.

```json
{
  "test": "board.move",
  "documents": { "cards": { "c1": { "title": "Old", "column": "Done", "archived": true } } },
  "args": ["c1", "Doing"],
  "expect": { "error": "not_found", "documents": "unchanged" }
}
```

### 7.1 Fields

| Field | Type | Required | Left out, it means | Rules |
|---|---|---|---|---|
| `test` | string | yes | | The dotted name of an operation of the pack (`unknown_operation`) that the library answers (`not_library_operation`). |
| `documents` | object | no | `{}`: an empty store | The seed (7.2). |
| `args` | array | no | `[]` | The call's arguments, positionally, checked against the operation's parameters with `Operation::check_args` (`crates/clax-surface/src/value.rs`) (`invalid_args`). `null`, or leaving an optional argument out, means "left out". |
| `expect` | object | yes | | What must hold (7.3). |

No other member, and no `null` as a member's value (a value inside `args`,
`expect.result` and a document body may be `null`). The members reserved for later versions (7.5)
are refused with `reserved_field`. In a pack that names 1.1 or later, a
member of an eval (7.7) in a library test is an unknown member
(`unknown_field`), and an array as `expect.documents` is of the wrong type
(`invalid_field`).

### 7.2 The seed: `documents`

An object whose keys are collection paths and whose values are objects whose
keys are document IDs and whose values are document bodies:

```json
{
  "cards":   { "c1": { "title": "Old", "column": "Done", "archived": true } },
  "columns": { "Doing": { "position": 1 } }
}
```

- A key of the outer object is a collection path (3.1 without `*`): an odd
  number of valid segments (`invalid_path`). A collection under `data/users`
  may be seeded; the library cannot reach it, which a case may test.
- A key of an inner object is a document ID: one valid segment
  (`invalid_path`).
- A body is what Clax's store accepts as a document: a JSON object, at most 32
  levels deep and 256 KiB as JSON, with no `{"__delete__": true}` marker
  (`clax_core::db::check_body`, which the store calls before a write)
  (`invalid_document`).
- Each seeded document is at version 1. Collections not listed hold nothing.
  The seed may hold collections outside `needs`.

### 7.3 `expect`

| Member | Type | Rules |
|---|---|---|
| `result` | any JSON value | The value the call must answer. It must itself be a value of the operation's result type (`Operation::check_result`, `value.rs`) (`invalid_result`). |
| `error` | string | The code the call must fail with: one of the operation's `@throws` codes, `conflict`, `forbidden` (8.8), `invalid_result` or `provider_error` (`undeclared_error`). `provider_error` is matched only for a cause other than running out of CPU or memory, which leaves the test inconclusive (7.4). |
| `documents` | `"unchanged"`, or an object | What the whole store must hold after the call. `"unchanged"` means exactly the seed. An object has the seed's shape (7.2) and is the whole store after: every collection that holds a document, every document, every body. |

Exactly one of `result` and `error` is given (`missing_field` when neither,
`invalid_field` when both). `documents` is optional; left out, the store is not
checked.

### 7.4 How a test is run and compared

- **Store and person.** A fresh scratch store is seeded from `documents`. The
  call is made as the store's owner, with no db rules, so `needs` (and the
  private-path rule of 3.2) is the only limit, as in the owner's own runs. The
  call never touches the clax's documents.
- **The call.** The operation is called through the library runtime of
  section 8, exactly as a run calls it: the arguments as `check_args` gives
  them back (one per parameter, `null` for one left out), the library's `clax`
  restricted by `needs`, the outcome judged as 8.8 says. The clock is frozen at
  `0` (1970-01-01T00:00:00Z) and `Math.random` is seeded with `0`.
- **Result.** The call's outcome is a result or an error code. A test with
  `result` passes its first part when the outcome is a result exactly equal to
  `result`; a test with `error` when the outcome is that code. The error's
  message is not compared.
- **Exact JSON equality.** Two values are equal when they are the same JSON
  type and: two numbers are equal as IEEE 754 doubles (`1` equals `1.0`); two
  strings have the same code points; two arrays have the same length and are
  equal element by element, in order; two objects have the same set of keys
  and equal values under each key, in any order. A key whose value is `null`
  is not the same as a key left out.
- **Documents.** The store after the call is read as a map from collection to
  document ID to body, leaving out collections that hold no document, and
  compared with `expect.documents` (or with the seed, for `"unchanged"`) by
  the same equality. Versions are not compared.
- **Where and when.** `clax pack test` runs a pack's cases from the command
  line: one line a case (`ok`, `FAIL` with what was expected and what came
  back and the documents' difference, or `INCONCLUSIVE` with why), the
  counts last, and exit status 0 only when every case passed (an
  inconclusive case is not a pass; `--json` tells the two apart). A publish that carries a pack runs that pack's tests, and a version
  is published only when they pass (9.2). A test that runs out of CPU or
  memory, or that the sandbox could not take, is run once more on a fresh
  store; if it still cannot be decided it is inconclusive, never failed
  (9.2) (`clax_pack_run::run_case`, `clax_pack::judge_case`).

### 7.5 Reserved for later minor versions

Evals (a model runs an agent on fixture documents) are not in 1.0, and come
in 1.1 (7.7); replays (a recorded script run again) are in neither, and come
in a later minor version. A pack that names 1.0 and uses any of these
members is refused (`reserved_field`), naming the member and saying it is
reserved:

- at the top level of a case: `eval`, `request`, `page`, `trials`, `pass`,
  `tiers`, `replay`, `script`, and `fixture` (an eval's fixture documents,
  read from a file of the pack);
- in `expect`: `calls`, `cost`;
- an array as `expect.documents` (assertions over documents, where a test
  has a whole store).

A pack that names 1.1 has the members of evals, so only `replay` and
`script` are reserved there, in an eval or a library test alike.

### 7.6 JSON Schema

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "urn:clax:pack-api:1.0:case",
  "title": "A case (library test), Pack API 1.0",
  "type": "object",
  "required": ["test", "expect"],
  "additionalProperties": false,
  "properties": {
    "test": {
      "type": "string",
      "pattern": "^[a-z][a-z0-9]*(\\.[A-Za-z_$][A-Za-z0-9_$]*)+$"
    },
    "documents": { "$ref": "#/$defs/store" },
    "args": { "type": "array", "default": [] },
    "expect": {
      "type": "object",
      "additionalProperties": false,
      "properties": {
        "result": {},
        "error": { "type": "string", "pattern": "^[a-z][a-z0-9_]*$" },
        "documents": {
          "oneOf": [
            { "const": "unchanged" },
            { "$ref": "#/$defs/store" }
          ]
        }
      },
      "oneOf": [
        { "required": ["result"] },
        { "required": ["error"] }
      ]
    }
  },
  "$defs": {
    "store": {
      "type": "object",
      "propertyNames": {
        "maxLength": 1000,
        "pattern": "^(?!\\.\\.?(/|$))[A-Za-z0-9_.~:@+-]{1,200}(/(?!\\.\\.?(/|$))[A-Za-z0-9_.~:@+-]{1,200}/(?!\\.\\.?(/|$))[A-Za-z0-9_.~:@+-]{1,200}){0,7}$"
      },
      "additionalProperties": {
        "type": "object",
        "propertyNames": {
          "pattern": "^(?!\\.\\.?$)[A-Za-z0-9_.~:@+-]{1,200}$"
        },
        "additionalProperties": { "type": "object" }
      }
    }
  }
}
```

### 7.7 Evals (1.1)

An *eval* runs one of the pack's agents with a model, on a scratch store
seeded from the case, and says what must hold when the run ends. A model's
run is a sample, so a case says how many trials to run at each model tier
and how many must pass. Its checks are exact and none asks a model's
opinion. An eval is a case of a pack that names 1.1 or later and has the
member `eval`; it is checked when the pack is (section 11, H), and run on
demand, never by a publish.

Built: the case's format and its checks (H13 to H16), the judging of a
trial (`clax_pack::judge_eval`, `case_status`, `cheapest`), the driver's
lane for eval runs (`[bot] eval_concurrency`), running trials (the
fixture scope, the eval routes of docs/contract.md, "A pack's evals",
the results kept) and `clax pack eval`. `clax pack test` and a publish
run a pack's library tests only, never its evals: an eval is run by
`clax pack eval`.

#### `packs/board/cases/groom-backlog.json`

```json
{
  "eval": "board/groomer",
  "request": { "ask": "Tidy the backlog." },
  "fixture": { "file": "fixtures/backlog.json" },
  "page": [{ "op": "board.selection", "answer": [] }],
  "expect": {
    "result": { "moved": { "min": 1 } },
    "documents": [{ "collection": "cards", "where": { "column": "Backlog" }, "count": 7 }],
    "calls": { "never": ["board.archive"] },
    "cost": { "steps": { "max": 6 } }
  },
  "trials": 5,
  "pass": 4,
  "tiers": ["quick", "default"]
}
```

#### `packs/board/cases/fixtures/backlog.json`

```json
{
  "cards": {
    "c1": { "title": "Write the spec", "column": "Backlog" },
    "c2": { "title": "Done: draw the board", "column": "Backlog" },
    "c3": { "title": "Plan the launch", "column": "Backlog" },
    "c4": { "title": "Done: pick a name", "column": "Backlog" },
    "c5": { "title": "Fix the login", "column": "Backlog" },
    "c6": { "title": "Write the docs", "column": "Backlog" },
    "c7": { "title": "Answer the mail", "column": "Backlog" },
    "c8": { "title": "Book the room", "column": "Backlog" },
    "c9": { "title": "Order the cake", "column": "Backlog" }
  },
  "columns": {
    "Backlog": { "position": 0 },
    "Doing": { "position": 1, "wip_limit": 2 },
    "Done": { "position": 2 }
  }
}
```

The groomer moves the two cards whose titles start with "Done:" and leaves
seven in the backlog, archives nothing, and takes at most six steps; four of
five trials at a tier must do all of that. Should a run ask the open page for
the viewer's selection, the page answers none.

#### Fields

| Field | Type | Required | Left out, it means | Rules |
|---|---|---|---|---|
| `eval` | string | yes | | `<pack>/<agent>`, each keeping its grammar (1.3) (`invalid_field`): an agent of this pack (`unknown_agent`). An eval of a variant is not in 1.1: a variant is a document of the clax, not a file of the pack. |
| `request` | any JSON value but `null` | yes | | The request the run is started with: a value of the agent's kind's request type, as a run's starter sends it (`Kind::check_request`, `crates/clax-surface/src/value.rs`) (`invalid_request`). Not checked when the agent's file is refused. |
| `fixture` | object | no | `{}`: an empty store | The documents the scratch store is seeded with, each at version 1: a store of 7.2's shape written here (`invalid_path`, `invalid_document`), or `{"file": "<path>"}`, a path relative to `cases/`, below `fixtures/`, ending in `.json`, keeping 1.2's path rules (`invalid_reference`), naming a file of the pack (`missing_reference`) whose whole text is such a store (`invalid_document`, naming the place in the file). An object whose `file` is a string is a reference: a store's collections are objects. |
| `page` | array | no | `[]` | How the open page answers the run's calls of its operations: each `{op, answer}` or `{op, error}`, and optionally `args`. `op` is the dotted name of an operation the page answers, one `page` lists or one tagged `@waits` (`not_page_operation`). `answer` is a value of its result type, as a page sends it (`Operation::check_answer`) (`invalid_result`); `error` an error code (`^[a-z][a-z0-9_]*$`). `args`, when given, are checked and given back as a call's (`Operation::check_args`) (`invalid_args`). |
| `expect` | object | yes | | What must hold when the run ends. Every member is optional. |
| `expect.result` | matcher | no | | The run finishes, with a result the matcher matches (below). |
| `expect.documents` | array | no | `[]` | Each `{collection, where?, count}`: the number of documents of `collection` (a collection path, `invalid_path`) whose top-level fields each equal `where`'s, by 7.4's equality, as `db.query`'s field equality selects them, is `count`, a whole number from 0 to 4,294,967,295. |
| `expect.calls.never` | array of patterns | no | `[]` | No call of the run matches one (`clax_surface::Pattern`, as an agent's `allow`: `invalid_pattern`, `duplicate_entry`). A call is named by its dotted name: `board.move`, or `db.query` for one of Clax's own surface. A pattern may name what the pack does not have. |
| `expect.calls.always` | array of patterns | no | `[]` | Each matches at least one call of the run. |
| `expect.cost.steps.max` | whole number | no | | The run commits at most this many steps: 1 to 4,294,967,295, as an agent's `max_steps`. Cost is asserted in steps, which do not move when prices do; credits are kept and shown, never asserted. |
| `trials` | whole number | no | `1` | Runs at each tier, 1 to 4,294,967,295. |
| `pass` | whole number | no | `trials` | How many of a tier's trials must pass, `1 ≤ pass ≤ trials` (`invalid_field`). |
| `tiers` | array of strings | no | `["default"]` | The model tiers the case runs at, in order: at least one, each a tier's name (5.1's grammar for `model`), each once (`duplicate_entry`). Whether a tier is one this Clax has is checked when a start runs at it (below). |

No other member, and no `null` as a member's value (a value inside
`request`, `answer`, `args`, `where` and `expect.result` may be `null`).
`replay` and `script` are reserved (7.5).

#### The result matcher

`expect.result` is matched, not compared:

- **An object** matches an object member by member: each member it names
  must be in the result and match; members it does not name are not
  checked.
- **`{"min": n}`, `{"max": n}` or both,** and no other member, bound a
  number, or an array's length: the value is at least `min` and at most
  `max`. Each is a number, and `min` is not above `max` (`invalid_field`).
- **`{"equals": v}`,** and no other member, is exact equality with `v`
  (7.4): a result that is itself an object holding `min`, `max` or
  `equals` is written so.
- **Any other value** is exact equality (7.4).

#### How a trial is judged

A trial is one run of the agent at one tier, on a fresh scratch store seeded
from `fixture`, as the case's owner with no db rules (as 7.4), with the
page's calls answered from `page`: by `args` (exact equality, 7.4) when an
entry gives them, else in order among the entries of that `op` that give
none; a call no entry answers ends `unavailable`. What the trial is judged by
is its *observation* (`clax_pack::EvalObserved`): how the run ended, the
result it finished with, the whole store after, the dotted names of its
calls in order, and the steps it committed.

- **How the run ended.** A run that finished is judged by every assertion.
  A run that ended otherwise (it failed, or stopped at the agent's own
  limits) fails `expect.result` when there is one, and is judged by the
  rest. A run that ended for a reason that says nothing of the agent (it
  ran out of the person's credits or the instance's caps, was cancelled, or
  could not be run) is *inconclusive*: no assertion is judged, and the trial
  is neither passed nor failed, as a test that runs out of compute is (9.2).
- **The verdict.** A trial passes when every assertion holds. One that does
  not pass lists each assertion that did not hold, in the order of the case,
  with what was expected and what was got:
  `expect.documents[0]: cards where {"column":"Backlog"}: count 7, got 9`.
- **A case at a tier.** It passes when at least `pass` of its trials pass;
  it fails when, even with every inconclusive trial passing, fewer than
  `pass` would; else it is inconclusive (`clax_pack::case_status`).
- **The cheapest tier.** Of the tiers a case passes at, the cheapest, in
  the order `quick`, `default`, `complex` (`clax_pack::cheapest`): the
  cheapest tier at which the agent still passes.

`clax_pack::judge_eval` judges a trial, purely: running the trials is the
server's, binding the pack of the clax's current version as any new run
does (9.1), in a lane of its
own (`[bot] eval_concurrency`), paid for by whoever asked.

#### How an eval is run

- **What runs.** An eval runs the eval cases of the pack in the clax's
  current version, at its hash; a current version with no pack of that
  name has none to run (409 `no_pack`, "this clax's current version has no
  pack `x`"), and the pack binds only as any new run's does (9.1: 400
  `tests_failed`, 409 `tests_inconclusive`). A start during which the
  current version's hash of the pack changed is refused 409
  `pack_changed`. Running a hash that is not the current version's is not
  in 1.1.
- **Who runs it, and who pays.** Who answers for the clax, and their
  agents (`clax pack eval`, `POST /api/artifacts/<id>/packs/<name>/
  evals`): on a person's own Clax the owner; on a hosted one (a native
  daemon in hosted mode, or the Worker where it runs packs) the clax's
  maker (the instance's admin only at a clax they made). Anyone else is
  refused `not_permitted`. Each trial is a run of the case's agent on the
  tier's model, under the agent's limits, acting for its starter and paid
  as their runs are (on a hosted Clax, in their credits).
- **The plan, and its start.** A start is two requests. The first, with
  `dry_run: true`, makes nothing and answers the *plan*: `{pack, hash,
  build, cases: [{name, agent, tiers, trials, pass}], runs, max_credits}`,
  `max_credits` the most the runs may spend (each case's runs at its own
  `max_run_credits`, the agent's within the instance's; a run may pass it
  within the step that reaches it). The start names the plan's `hash` and
  `max_credits` (`invalid_request` without them) and runs only that plan:
  when the plan it would make now differs, it is refused `plan_changed`,
  its message saying what changed (the current version's hash, the most the runs
  may spend, or both), now and as told. `clax pack eval` makes the dry
  run, says the plan, asks to go on (unless `--yes`) and starts it; on
  `plan_changed` it says to run the command again, which says the plan as
  it is now.
- **What a start chooses.** `cases` (`--case`) runs only those cases.
  `tiers` (`--tier`) chooses among each case's own tiers and never adds
  one: a case with none of them is left out, and a start that leaves no
  case is refused `no_evals`. A tier this Clax has no model for is refused
  (`invalid_settings`, naming the tiers it has) only when the start asks
  for it or would run a case at it. `trials` (`--trials`) runs that many
  trials at each tier instead of each case's own, and a case then passes
  at a tier when `pass` of them pass, or every one when it runs fewer
  than `pass`.
- **The live runs.** A plan whose runs are more than a person may have
  live (the hub's `runs_per_registration`, 16) is refused `too_many_runs`,
  a dry run too. The owner's runs of other evals that have not ended are
  counted only at the start, in the transaction that makes the runs, so a
  plan a dry run said may still be refused `too_many_runs` there.
- **A cancel, and a deleted clax.** `DELETE …/evals/<eval>` cancels the
  eval: its runs that have not ended are stopped, its `status` is
  `cancelled` (`ended_at` then), and each trial so stopped stays pending
  until its run has ended, then is judged inconclusive; the eval is
  settled when no trial is pending. `clax pack eval` follows a cancelled
  eval until it is settled, says every trial, and says the eval was
  cancelled. Deleting the clax stops its evals' runs at once, in the same
  request, as it stops every run of the clax (9.1), and removes the evals; `clax pack eval` then says the eval is
  gone because its clax was deleted.
- **The fixture scope.** A trial's run has no artifact. Its one binding is
  the pack's, at the pinned hash, naming the trial: its library's
  documents are a scratch store of its own, made and seeded from `fixture`
  when the eval starts, reached as its owner with no db rules, a write
  landing there alone; its page operations are answered from `page`; it
  holds nothing of Clax's own surface, so no document, file, thread or
  long-lived state of the clax. No listing of the
  clax's runs shows a trial, and nothing it does is announced to the clax's
  viewers.
- **"In order"** among `page`'s entries is counted from the run's journal
  of calls (by the arguments' hash for the entries that give `args`), so a
  step made again, a parked run and a restarted Clax answer alike.
- **The end, read.** `finish` is finished. A run that gave up, or stopped
  at its run caps (`run_cap`: the agent's limits, within the instance's),
  ended for a reason of the agent's. Any other stop (credits, a cancel, the
  model or the key), a run that could not go on, and a trial whose scratch
  store is gone are inconclusive; a store that cannot be read for another
  reason leaves the trial to be judged when it can be. A trial is judged
  once its run has ended, from the run's row and its store, and kept,
  whether the eval was cancelled or not; the scratch stores go when every
  trial is judged, or with the clax, whose evals' runs are stopped when
  it is deleted. No task follows an eval: Clax judges every trial whose
  run has ended when the eval's state is read and on its own, from what
  it keeps (the native daemon as runs end, the Worker from its alarm), so
  a restart or an eviction loses no judgement.
- **`steps`** counts the run's committed turns and script steps.

#### JSON Schema

A case of 1.1 is a library test of 7.6 or an eval:

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "urn:clax:pack-api:1.1:case",
  "title": "A case (library test or eval), Pack API 1.1",
  "oneOf": [
    { "$ref": "urn:clax:pack-api:1.0:case" },
    { "$ref": "#/$defs/eval" }
  ],
  "$defs": {
    "eval": {
      "type": "object",
      "required": ["eval", "request", "expect"],
      "additionalProperties": false,
      "properties": {
        "eval": {
          "type": "string",
          "pattern": "^[a-z][a-z0-9]*/[a-z][a-z0-9]*(-[a-z0-9]+)*$"
        },
        "request": { "not": { "type": "null" } },
        "fixture": {
          "oneOf": [
            {
              "type": "object",
              "required": ["file"],
              "additionalProperties": false,
              "properties": {
                "file": { "type": "string", "pattern": "^fixtures/.+\\.json$" }
              }
            },
            { "$ref": "urn:clax:pack-api:1.0:case#/$defs/store" }
          ]
        },
        "page": {
          "type": "array",
          "items": {
            "type": "object",
            "required": ["op"],
            "additionalProperties": false,
            "properties": {
              "op": {
                "type": "string",
                "pattern": "^[a-z][a-z0-9]*(\\.[A-Za-z_$][A-Za-z0-9_$]*)+$"
              },
              "args": { "type": "array" },
              "answer": {},
              "error": { "type": "string", "pattern": "^[a-z][a-z0-9_]*$" }
            },
            "oneOf": [{ "required": ["answer"] }, { "required": ["error"] }]
          }
        },
        "expect": {
          "type": "object",
          "additionalProperties": false,
          "properties": {
            "result": {},
            "documents": {
              "type": "array",
              "items": {
                "type": "object",
                "required": ["collection", "count"],
                "additionalProperties": false,
                "properties": {
                  "collection": { "type": "string" },
                  "where": { "type": "object" },
                  "count": { "type": "integer", "minimum": 0, "maximum": 4294967295 }
                }
              }
            },
            "calls": {
              "type": "object",
              "additionalProperties": false,
              "properties": {
                "never": { "type": "array", "uniqueItems": true, "items": { "type": "string" } },
                "always": { "type": "array", "uniqueItems": true, "items": { "type": "string" } }
              }
            },
            "cost": {
              "type": "object",
              "additionalProperties": false,
              "properties": {
                "steps": {
                  "type": "object",
                  "additionalProperties": false,
                  "properties": {
                    "max": { "type": "integer", "minimum": 1, "maximum": 4294967295 }
                  }
                }
              }
            }
          }
        },
        "trials": { "type": "integer", "minimum": 1, "maximum": 4294967295, "default": 1 },
        "pass": { "type": "integer", "minimum": 1, "maximum": 4294967295 },
        "tiers": {
          "type": "array",
          "minItems": 1,
          "uniqueItems": true,
          "items": { "type": "string", "pattern": "^[a-z][a-z0-9_]*$", "maxLength": 64 },
          "default": ["default"]
        }
      }
    }
  }
}
```

---

## 8. The library runtime

### 8.1 How `lib.js` is written

`lib.js` is an ECMAScript module. Its top level may hold any declarations and
statements a module may (functions, classes, `const`, `let`, top-level
`await`), with the import and export limits of 8.3. Each library operation is
one static export, an `async` function, and nothing else is exported.

**The export's name is the operation's name below the surface**, exactly as
the manifest notation and `pack.json`'s `page` write it:

| Operation (dotted name) | Export name | Written as |
|---|---|---|
| `board.cards` | `cards` | `export async function cards() { … }` |
| `board.move` | `move` | `export async function move(id, to) { … }` |
| `board.columns.list` | `columns.list` | `async function listColumns() { … }` and `export { listColumns as "columns.list" };` |

An operation directly on the surface is exported by an
`export async function` declaration of its name. An operation in a namespace
has a dotted name, which is no identifier, so it is exported by an export
clause with a string export name (ECMAScript 2022, "arbitrary module
namespace names"), bound to a top-level `async function` declaration of any
local name. Either form may be used for an operation on the surface
(`export { moveCard as move };` is the same as the declaration form).

Why this rule and not another:

- It is one-to-one. Every operation has exactly one export name and the names
  never collide. The last name alone collides as soon as two namespaces have
  an operation of the same name (`cards.list` and `columns.list`). Joining
  the names with `_` or `__` collides with names that already hold those
  characters, since an operation's name is any identifier (`a.b_c` and
  `a_b.c`).
- It is the name Clax already uses for the operation below the surface: the
  manifest's `name`, `pack.json`'s `page`, so the validator compares sets of
  the same strings.
- The common case, an operation on the surface, is the plain
  `export async function move` the design shows.
- String export names are only parsed, never run: the transform of 8.4
  removes every export before the engine sees the code and writes a default
  export of its own, so the engine need not support them.

The library's operations are the operations of the surface that the page does
not answer (2.1). The set of static export names must equal that set: an
operation with no export is refused (`missing_export`), and an export that
names no library operation, including one the page answers, is refused
(`unexpected_export`). `lib.js` exists exactly when that set is not empty
(`missing_file`, `unexpected_file`).

A library operation is called with exactly as many arguments as the
operation has parameters, as `Operation::check_args` gives them back
(`crates/clax-surface/src/value.rs`): an optional argument left out is
`null`. Treat `null` as "left out".

### 8.2 What an export function does

It receives the checked arguments, may read with `clax.db.*` (8.5) and write
with at most one `clax.db.batch` (8.6), and either returns the operation's
result, or throws `clax.error(code, message)` with one
of the operation's `@throws` codes (8.7). Section 8.8 says how every ending is
judged.

### 8.3 Module syntax that is refused

`lib.js` is parsed as a module (strict mode, top-level `await` allowed).
The parser recurses once for each level of nesting, so a validator runs it
on a stack sized from the text's bytes, enough for any nesting the text
could hold (`clax_stack`); where that stack cannot be had the file is
refused `too_large`, and no text is refused for its shape or length. Text that does not parse as a module is refused
(`library_syntax`), which refuses a top-level `return`, `new.target`
at the top level and a name exported twice. These early
errors of strict code are refused `library_syntax` too, though the parser
leaves them to later analysis: `with`, `delete` of a plain name, a number
with a leading zero (`010`, `08`), an octal escape in a string (`"\01"`,
`"\8"`), and a name an export is bound to declared twice at the top level.
Other early errors of a module that the parser does not make (assigning to
`eval` or `arguments`, a parameter named twice in strict code, and the like)
are not refused here: the engine refuses the module when it compiles it,
and each call of the library ends `provider_error` (8.8); on the hosted
Worker, whose library service compiles every library of the clax as it
loads (8.4), so does every call of the clax's libraries. A pack's cases
(9.2) find it before it is published. Then these are refused
(`library_module`), each naming the line of the first:

- every `import` declaration (`import x from "…"`, `import "…"`,
  `import * as ns from "…"`), `import(…)` and `import.meta`: a library loads
  nothing;
- `export default`, in any form, `export { f as default }` included;
- every re-export: `export * from "…"`, `export * as ns from "…"`,
  `export { a } from "…"`;
- `export const`, `export let`, `export var`, `export class`, an exported
  function that is not `async` (`export function f`), and an exported async
  generator (`export async function* f`);
- an export clause that names a binding which is not a top-level
  `async function` declaration (not a variable holding an async arrow
  function, not a class, not a generator);
- a top-level binding named `JSON` (refused since a call line used it;
  the service's JavaScript captures `JSON` before any library runs) or
  `clax` (a library is given `clax`: the module a service loads binds it on
  its first line, 8.4, and the page passes it as a parameter of the
  function it makes of S′, 8.11): a declaration at the top level, or a
  `var` anywhere outside a function, which binds there;
- a hashbang line (`#!…`) at the start;
- `<!--` anywhere outside a string, a template, a regular expression and a
  comment: a module reads it as operators (`a <!--b` is `a < !(--b)`) and
  a script as the start of a comment, so a reader who takes it for a
  comment misreads the code. The rule predates the library service, when
  a library ran as a script; a library service and the page both load a
  library as a module (8.4, 8.11). (`-->` at the start of a line, which a
  script also reads as a comment, is a syntax error in a module:
  `library_syntax`.)

### 8.4 The transform: from `lib.js` to the module a library service loads

A clax's libraries run in one **library service**: one sandbox, apart from
the model's script, holding every library of the clax a run binds (and the
libraries they depend on, 8.10), each as an ES module
(`clax_bot_sandbox::Service`, `crates/clax-bot-sandbox/src/lib.rs`, "Library
services"). Within one execution of a step's script, the first call of a
library operation starts it, every later call of any of its libraries is
served by it, and it ends with the script execution (8.9 says what a library
may keep while it lives). For each pack with a library, Clax makes the module
`M` from `lib.js`'s text `S` so:

1. Parse `S` as a module and apply 8.3.
2. Make `S′` from `S` by replacing with spaces (U+0020), byte for byte:
   - for each `export async function` declaration, the bytes from the start
     of `export` up to the start of `async` (`export` and the white space
     after it);
   - for each export clause, the bytes from the start of `export` to the end
     of its closing `}` and, when present, its `;`, keeping every line feed
     inside it as a line feed.
3. `M` is the concatenation of:
   - `const clax = __claxPack(<name>, <token>); ` on its first line, which
     the engine writes when it loads the module: `<name>` the pack's name and
     `<token>` a token of the engine's own for this pack in this start of the
     service, each a JSON string literal;
   - `S′`;
   - a line feed;
   - `export default { __proto__: null, "<op>": L, … };`, one member for
     each export: its name below the surface, written as a JSON string
     literal, and `L`, the local name of the top-level async function it is
     bound to;
   - a line feed.

The service loads `M` as the module `packs/<name>/lib.js` the first time one
of the pack's operations is invoked, and evaluates it once. A call of
operation `op` with checked arguments `A` (a JSON array) is then the
function the default export maps `op` to, called with the elements of `A`,
parsed with `JSON.parse` by the service's own JavaScript
(`crates/clax-bot-sandbox/src/service.js`): a key `"__proto__"` in an
argument stays an own property, as in every value the prelude gives a script.
The module's `clax` holds the five `db` operations of 8.5, each operation
`needs.packs` declares (`<pack>.<op>`, 8.10), and the function `error` (14.1
item 4); its clock and random numbers are the call's (8.9)
(`clax_pack::service_module`, `clax_pack_run::service_spec`,
`clax_pack_run::call_library_at`).

What this keeps and why:

- **Line numbers.** Line N of `lib.js` is line N of `M`, so an error message's
  `(line N)` points into `lib.js`. Only line 1's columns move.
- **Module semantics.** `M` is a module: strict, top-level `this` is
  `undefined`, top-level `await` works, function declarations are hoisted.
  Its top level runs once each time the service starts, and its top-level
  bindings live as long as the service (8.9: a cache, never the record).
- **Each pack its own `clax`.** The global `__claxPack`, which no code can
  replace (non-writable, non-configurable), gives a pack's `clax` only for
  its token, and only that module's text holds it: no library's code can
  take another pack's `clax`, and the host knows which pack every inner call
  is of (8.5, 8.6 and 8.9 hold each pack to its own `needs`, one write,
  journal places and charge line). The packs of one clax still share one
  realm, as one author's code: one library can change a built-in another
  uses, so `needs` hold each library to what its author declared and are
  not a boundary between the packs of a clax. The boundaries that hold are
  the clax's own (no library reaches another clax's) and the run's
  person's rights, which the host enforces on every call.
- **A default export.** It is the one export no binding of the library can
  collide with, and needs no string export name, which not every engine
  takes.

For the example of section 12, the first line and the last of `M` are:

```js
const clax = __claxPack("board", "<token>"); // The board's library: one call of one operation per fresh sandbox.
export default { __proto__: null, "cards": cards, "columns.list": listColumns, "move": move };
```

and `export async function move(id, to) {` becomes
`       async function move(id, to) {`, and the line
`export { listColumns as "columns.list" };` becomes spaces. (The example's
first comment predates the library service: its calls share one.)

### 8.5 Globals and the `clax` object

A library sees:

- the ECMAScript built-ins, except that code generation from strings is off:
  `eval`, `Function` and the async and generator function constructors throw
  `EvalError` (`service.js`);
- `Date`, whose clock is frozen, and `Math.random`, seeded (8.9);
- `console.log`, whose lines are kept with the call's outcome under the
  sandbox's log limit (`lib.rs`, "Logs"), never shown to the model,
  printed by `clax pack test` and given in a refused publish's report
  (9.2). A run journals them with the call: its step view gives each pack
  call `library: {calls, logs?, compute?}`, the logs to whoever sees the
  step's own logs; a reader of the artifact sees the inner calls'
  operations and outcomes alone;
- `clax`, below.

There is no `fetch`, no timer, no module loading, no DOM. What else one
engine has that another lacks (the native QuickJS sandbox, the Worker's
isolate) is not part of the Pack API; a library relies on ECMAScript 2022's
built-ins, `clax` and `console.log` only.

The library's `clax` holds the four read operations of Clax's own `db`,
quoted from `crates/clax-bot/src/clax.d.ts` (`db.collections`, `db.list`,
`db.get` and `db.query`, with the interfaces they use), one write
operation, `db.batch`, and the function `clax.error`. The declaration
without `clax.error` is `crates/clax-pack-run/src/library.d.ts`, which a
test holds equal to this text, and its four reads to Clax's:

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
  /** Pack API: an error that ends the operation with `code` (8.7). Not a host call. */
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
call ends `provider_error` (8.8). Clax's own `db.batch`, which the model's
scripts have, takes the same writes; a library's differs in its rules
(one a call, each entry pinned to the version read: 8.6) and its code
`one_write`.

Each call is checked, in this order, and a call that fails a check rejects
with a host error and never reaches the store:

1. Its arguments against the declarations of the five `db` operations
   above (`Operation::check_args`), as a model's script call is, and a
   batch entry's `if_version` and a list's `limit` a whole number from 0
   (an `Int` may be negative): `invalid_args`.
2. For `db.batch`: that the call has made no earlier `db.batch`, whatever
   that one's outcome (a batch refused for its arguments counts): `one_write`
   (8.6).
3. Each collection the call names against `needs` (3.2): a read operation
   needs a `read` pattern that covers its collection, and every entry of a
   batch a `write` pattern; a document's collection is that of the path
   `<collection>/<id>`, so an ID that holds `/` names a collection below;
   no path under `data/users` or a `{self}` prefix is covered
   (`Rules::private_to`, `crates/clax-core/src/db.rs`, under the clax's own
   db rules; with none, only `data/users`): `forbidden`, with a message
   naming the collection and saying it is outside the pack's `needs`, or
   that it is private to each viewer for a private path.
   `db.collections()` is not checked; its answer is filtered (3.4).
4. For a read: that the run's person may still reach the clax (9.1):
   `forbidden`.
5. For `db.batch`: the pinning rule of 8.6: `invalid`.
6. The store's own checks, as the run's person at that person's level:
   `forbidden` and the codes each operation declares. A `db.batch` made
   again under its operation ID (8.6) is answered first with what it
   answered, before anything that could refuse it; otherwise the check of
   4 is made for it inside the write's own transaction, where the store
   allows it, with that the hash may write (9.4): `forbidden`, with the
   reason `pack_data_changed` at the start of the message.

`db.query` answers every document that matches, paging through the store
as long as it takes, up to the store's bound on a query without a limit
(`MAX_UNLIMITED_QUERY_BYTES`, `crates/clax-store/src/docs.rs`, 32 MiB of
the documents' JSON): past it the call rejects with `too_large`, never with
part of the answer. `db.list` answers one page and the cursor of the next.

The library acts as the run's person (the scratch store's owner in a test).

### 8.6 One write a call: `db.batch`

A library call makes at most one write, and that write is all-or-nothing. The
library reads what it needs, then sends one `clax.db.batch` of sets, updates
and deletes, and returns.

- **One batch.** A second `db.batch` in the same library call, after a first
  that succeeded or failed, rejects with `one_write` and reaches nothing. A
  library that changes several documents puts them in one batch.
- **None from a read.** A call of an operation tagged `@read` writes
  nothing: its `db.batch` rejects with `forbidden` and reaches nothing, and
  so does every write below it (8.10). The checks of a pack at publish
  cannot refuse such a library: whether a function reaches `clax.db.batch`
  is known only by running it (a helper a read and a write share, a name
  computed at run time), so this refusal at run time is the rule.
- **All or nothing.** The batch goes to the clax's store as its existing
  batch: up to 50 writes in one transaction, each document at most once, all
  land or none do (`clax_store::app_data::check_batch` and
  `doc_batch_visible`, `crates/clax-store/src/app_data/mod.rs`). A failure leaves every document as it was.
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
  the entry.
- **A batch guards only the documents it writes.** A pin is checked for an
  entry of the batch and for nothing else, so a document the call read and
  did not write may change before the batch lands, and a document another
  call adds to a collection this call queried is never seen. A rule that
  spans documents (a column's limit over its cards) holds only when every
  call that could break it writes one document they all share, pinned. The
  example's `move` writes the target column for this reason (section 12).
  The store has no pin on a document a batch does not write, and none on a
  collection (14.1, item 27).
- **Fifty writes is the ceiling.** A change that touches more than 50
  documents cannot be one library call. The model's script makes several
  calls, and the change is all-or-nothing within each call only.
- **Conflict is passed on, never retried.** When another write landed first,
  the batch rejects with `conflict`, naming the entry. The library passes it
  on, by not catching it or by rethrowing it, and the operation ends with
  `conflict` (8.8). It never retries inside the call: the model's script may
  call the operation again, which is a new call with fresh reads. A `conflict`
  is not retryable from inside the library because the count of its calls
  would then depend on other runs' timing.
- **The answer.** On success, one `DocRef` per entry, in the entry order, with
  the new version (a delete's is the version it deleted).
- **The journal.** The library's inner calls are journaled under the outer
  call, at places of their own outside the model script's range. The batch is
  one entry: the hash of its whole argument list, and on success the store's
  answer for every entry; on failure the outcome, `{code, message, op,
  path}`, with the failing entry's index and path (`op` and `path` are left
  out of a refusal that names no entry). The batch is made under
  that entry's operation ID, so the same batch made again (a step attempted
  again after a crash) answers what it answered and writes nothing. A batch
  made with other arguments at a place whose operation ID holds one that
  landed (its row lost, and the call made again on another path) is not
  refused: it ends the library call `replay_diverged` (8.8), and nothing is
  kept at its place. A replay can therefore never apply part of a batch,
  and never apply one twice.

### 8.7 Failing an operation: `clax.error(code, message?)`

`clax.error(code, message)` returns, and does not throw, an `Error` whose
`name` is `"HostError"`, whose `code` is `code`, whose `message` is `message`
(or `code` when `message` is left out or not a string) and whose `retryable`
is `false`. It is one of the sandbox's own host errors, known by identity as
those an inner call rejects with are (`service.js`): an object made to
look like one is not. A library ends an operation with a code by throwing it:

```js
throw clax.error("not_found", `there is no card ${id}`);
```

`code` is lowercase letters, digits and `_`, starting with a letter: the
error-code grammar of the surface (`crates/clax-surface/src/lib.rs`, "The
checks"), and at most 64 bytes, a bound of `clax.error`'s own
(`crates/clax-bot-sandbox/src/service.js`) that the surface's grammar does
not have; any other `code` makes `clax.error` throw a `TypeError`, which
settles the call `provider_error`. So an operation may declare a
`@throws` code over 64 bytes, which `clax pack check` does not refuse and
its library can never throw. The message the operation settles
with is cut to 4 KiB, as a host's is (`HubLimits::message_bytes`,
`crates/clax-bot/src/bot_surfaces.rs`).

### 8.8 How a library call ends

The model's script called `clax.<pack>.<op>(…)`. Before the library runs,
Clax checks the arguments against the pack's surface (`invalid_args`) and
that the run's person may still
reach the clax (`forbidden`, which Clax gives whatever the operation
declares; 9.1). Then the library runs, and its call settles so:

| The library | The model's call settles as |
|---|---|
| Returns a value that the operation's result type accepts (`Operation::check_result`, `value.rs`). A return of `undefined`, a function or a symbol (no JSON), or no `return`, is `null`. | That value |
| Returns a value the result type refuses, or one whose JSON is over the result limit | `invalid_result` (`CODE_INVALID_RESULT`, `crates/clax-surface/src/wire.rs`) |
| Throws a host error with the code `conflict` or `forbidden`, from wherever it came: a batch's or a read's, uncaught or rethrown, or the library's own `clax.error("forbidden", …)` (host errors are known by identity, and one cannot be told from another by its origin) | That code and its message, whatever the operation declares: the library passes these on |
| Throws any other host error (its own `clax.error`, or an inner call's rejection it did not catch) whose code the operation declares with `@throws` | That code and its message, not retryable |
| Throws a host error whose code the operation does not declare (such as an uncaught `one_write` or `invalid`), a code only Clax's core gives (`CORE_CODES`, `wire.rs`), or `unavailable`, which a library is never | `invalid_result`, the message naming the code: as `judge` settles a host's answer (`bot_surfaces.rs`) |
| Does not catch the `provider_error` of its call of another pack's library (8.10): that library failed, and so the call does | `provider_error`, the message naming the dependency's failure |
| Throws anything else (a `TypeError`, such as from calling `clax.db.set`; a value made to look like a host error), returns a value `JSON.stringify` cannot write (a `BigInt`, a cycle), fails to compile, or runs out of CPU, memory or calls | `provider_error` (`CODE_PROVIDER_ERROR`, `crates/clax-bot/src/surface.rs`), the message naming the cause and, where there is one, the line of `lib.js` |
| Is not run because the sandbox could take no script (`ErrorKind::Unavailable`, `lib.rs`); or, before its `db.batch` reached the store, is stopped because the documents, the journal or the check of 9.1 could not be reached (not a refusal: the inner call rejects with `unavailable`, its row is not kept, and nothing was written), whatever the library did then | `unavailable`, retryable |
| Is stopped so after its `db.batch` reached the store (whatever the store answered it, or with no answer), or after a row of an earlier attempt answered the batch, whatever the library did then | Interrupted: the call's outcome is not known to be recorded. Clax runs the same call again over the same journal and place (safe: the batch is under its operation ID, 8.6) before the script is answered; where it cannot, `unknown_outcome`, not retryable, as for a write whose host did not answer (`CODE_UNKNOWN_OUTCOME`, `wire.rs`) |
| Is cancelled (the run is stopped) before anything of its call tree may have written | `cancelled`, not retryable |
| Is cancelled after a write of its call tree reached the store, or, made again after an earlier attempt began it, runs out of CPU, memory or calls: its write may have landed | Interrupted, as above (`unknown_outcome`) |
| Runs again after a crash and makes a call that differs from the one journaled at its place, or a `db.batch` that differs from the one the store holds under its place's operation ID, whatever the library did then | `replay_diverged`: the script's replay ends there, and nothing is journaled at the call's place |

Whatever the ending, the call's batch either landed whole or not at all, so
no ending leaves half a change.

### 8.9 Determinism

A library must be a deterministic function of its arguments, the documents its
calls read, the clock and the seed, because a crash partway through a call
runs the library again from the start, each inner call answered from its own
journal row.

- **Every inner call has a row, but those that fail.** Every inner call
  that reaches Clax has a journal row, a refusal included. An inner call
  that the documents, the journal or the check of 9.1 could not answer (a
  failure, not a refusal) has none, and stops the library call: as
  `unavailable`, retryable, before its `db.batch` reached the store, and
  interrupted after (8.8). A call whose place holds a row is answered from
  it, before any check of 8.5; a replayed `db.batch` still counts as the
  call's one write, and a replayed read as a read for the pins of 8.6. A
  call that differs from the row at its place (another operation, or
  other arguments) ends the library call `replay_diverged` (8.8). A run
  keeps the rows at places `2^52 + outer_seq * 2^32 + i * 2^24` of its call
  journal, `i` the inner call's number from 1: above every place a
  script's call or an `ending` notice takes, on purpose, so no reader of a
  script's calls takes one for the model's, and a run that is stopped
  gives them no call event of their own (their outer call has one).

- **A library's memory is a cache, never the record.** A library runs in the
  clax's library service (8.4), which lives while one execution of a step's
  script does: what its module keeps (a top-level binding, a closure, a
  property of `globalThis`) is seen by its later calls while the service
  lives, and the service may start again cold between any two calls (a step
  executed again, the next script execution, a stop that took it down,
  below). What must last goes through `db`. A library must give the same
  answer whether or not it remembers earlier calls: a call made again after
  a crash runs against a cold service. A library that breaks this answers a
  call made again otherwise: with another result, silently, when its memory
  changed only its answer, or `replay_diverged` (8.8) when its memory
  changed which inner calls it made, at the first place whose row it no
  longer matches. Calls a step journaled are answered from their rows and
  invoke nothing. Code a call left running (a promise it did not await)
  runs on in the service: a `clax` call it makes once no call of its pack
  is in progress rejects `script_finished`, and one it makes during a later
  call of its pack is that call's.
- **Clock.** `Date.now()` and `new Date()` give the step's frozen time
  (`Determinism::now_ms`, `lib.rs`), the same the model's script sees
  in that step, for the whole call. In a test it is `0`. In the service the
  clock is the call's in progress started last (a dependency's call while it
  runs, 8.10).
- **Randomness.** `Math.random()` is the sandbox's seeded sequence
  (`seeded_random`, `lib.rs`; `service.js` in the service), seeded with
  the first four bytes, read big-endian, of the SHA-256 of the UTF-8 text of the outer call's operation ID
  `bot:<run>:<step>:<seq>` (its journal row's key is `(run_id, step_n, seq)`).
  In a test the seed is `0`. Each call draws its own sequence from its seed,
  a dependency's call (8.10) its own: the first four bytes, read big-endian,
  of the SHA-256 of `<s>.<i>`, its caller's seed `s` and its inner call's
  index `i` in decimal, so a call answered from the journal
  takes nothing from the sequence of the call that made it.
- **No other input.** No I/O but `clax.db`, no timers, no code generation.
- **No waiting.** None of a library's operations waits, so a library call
  never parks.
- **Limits.** Each call runs under the library limits, apart from the
  model script's. They are fixed, not settings of the environment: the
  sandbox's defaults (`clax_bot_sandbox::Limits::default()`,
  `lib.rs`), its CPU no more than the run's script CPU setting: 2 s
  of CPU, 200 inner calls (at most `clax_pack_run::MAX_INNER_CALLS`,
  since an inner call's number is one byte of its journal place), 32 KiB of logs, 64 KiB of
  result, 256 KiB of arguments a call, each held to its own call; and
  64 MiB of memory, held to the service, which every library of the clax
  shares (one heap, where a chain of sandboxes once had 64 MiB each). A
  call's CPU is what the engine ran while it was the innermost call in
  progress. Running past one is `provider_error`. A call and the calls of
  other packs' libraries it makes (8.10) spend these limits together.
- **A stop takes the service down.** A call that runs past its CPU, its
  inner calls or the service's memory, that a watchdog stops, or whose run
  is cancelled, ends with that error, and so does every call of the
  service in progress (its callers in a chain of dependency calls); the
  next call starts the service again, cold. A call that throws, returns
  what its result type refuses, or awaits what never settles ends alone,
  and the service stays up.
- **One step's calls share the script's CPU.** The library calls one step
  of a run makes (each with the calls of other packs' libraries it makes)
  share the CPU limit of the step's own script (the run's script CPU
  setting, 2 s by default), beside the script's own use of it: each call
  runs under the least of its own CPU limit and what the step's earlier
  calls left, and once nothing is left a call is not run and settles
  `provider_error` ("… used all of their … ms of CPU"), journaled and
  charged nothing, as a library that runs out of CPU does; the script
  may catch it and goes on. A call an earlier attempt of the step began
  is run under its own limit whatever is left (its write may have
  landed), and what it uses counts. A step made again (after a crash or a
  cut) starts with the whole budget, and its calls the journal answers
  use none of it. So a step's library compute is bounded by its script's
  CPU limit, not by its call limit times a library's. The calls before
  the last left something, so used under the limit `C` together; the last
  was given `L ≤ C`, and its tree uses under `L` in calls that ended
  before its last nested call began, plus a live chain of at most 4 calls
  (8.10), of which only the innermost runs. Natively each call stops at its
  CPU limit: at most `C + L + 4L ≤ 6C`, 12 s with the defaults. On the
  Worker the watchdog lets a call be busy four times its CPU limit (at
  least half a second), and the platform holds each call, a request to the
  service's isolate, to the service's `cpuMs` (`L` at most): at most
  `C + L + 4 × 4L ≤ 18C`, 36 s, beside the script's own `4C`, 8 s: `22C`,
  44 s in all, under the 10 minutes an alarm of the Worker gives a tick
  (`alarm_budget`, `crates/clax-worker/src/bot.rs`) for a script CPU
  setting up to about 27 s. The service as a whole is bounded by these
  calls' CPU, by its memory (64 MiB natively; the platform's 128 MiB
  isolate on the Worker) and by its life, one script execution.
- **Metered as the script is.** What a library call is charged and held to
  is what its service measures for it, as the model's script is: natively
  the CPU time QuickJS measures while the call is the innermost in
  progress; on the Worker the time the service's isolate was busy on the
  call (wall time not spent waiting on its host calls), which counts its
  start-up and scheduling delays, since the platform reports no CPU
  time to the caller (`crates/clax-worker/src/sandbox/mod.rs`, "Limits
  and metering"). Each call is charged on its pack's own line, at the
  larger of the memory limit and the service's peak. Memory on the Worker
  is not measured: each call is charged at the platform's 128 MiB. A library near its CPU limit may therefore
  end `provider_error` on the Worker where it passes natively, and is
  charged more there; the two are not made equal.

### 8.10 Dependencies on other packs

A pack may use other packs of the same clax. A dependency is a declared,
checked call, never an import: 8.3 still refuses every `import`.

- **Declared.** `needs.packs` (2.1) names each pack this library may call and
  which of its operations. A name that is not a pack listed in `clax.json` is
  refused (`unknown_pack`); a pack that names itself, or dependencies that
  form a cycle, are refused (`dependency_cycle`), and so is a pack from
  which a chain of dependencies passes through more than 4 packs, itself
  included (`dependency_too_deep`); an operation the named pack
  does not have is refused (`unknown_operation`), and so is one its page
  answers (`not_library_operation`), since a library never waits.
- **Called.** For each declared operation the library's `clax` holds
  `clax.<pack>.<operation>(…)`, with the declaration the other pack's surface
  gives it. A call is checked against that surface as a model's script call
  is (`invalid_args`), and answered by the other pack's library in the same
  library service (8.4), invoked from inside the caller's host call while
  the caller waits, as the run's person, with that pack's own `clax` and
  `needs` and nothing of the caller's. A library is never entered while one
  of its operations runs: dependencies form no cycle, and a service ends
  such a call thrown. It settles as 8.8 says; an error comes back to the
  caller as a host error with its code, which the caller may catch or pass
  on. An operation not declared is not a property of `clax.<pack>`.
- **One write.** A call to an operation that is not tagged `@read` is the
  calling library's one write (8.6): after it, a `db.batch` or another such
  call rejects `one_write`, and after a `db.batch` such a call does.
- **Nothing written below a read.** While a call of an operation tagged
  `@read` runs, a `db.batch`, or a call of an operation not tagged `@read`,
  by its library or by any library below it, rejects `forbidden` and
  reaches nothing (8.6, "None from a read").
- **Held as the callers are.** Before each such call, while nothing of the
  tree has landed, the caller's own check of 9.1 is made (as a write, for an
  operation not tagged `@read`), and a library's write is refused
  (`forbidden`, `pack_data_changed` where 9.4 says) when its own hash, or the
  hash of any library above it in the chain, may not write. Once a write of
  the tree reached the store, no check of 9.1 is made again in it: every
  call of the tree ends with its answer, or interrupted (8.8).
- **One budget.** The chain spends the outer call's limits (8.9) together:
  every inner call, at every level and the calls between packs included,
  counts toward the one limit of inner calls; each nested call runs under
  the CPU the chain has left, and the chain's CPU is checked as each call
  ends (a call's CPU is known when it ends, so a live chain of
  `PLACE_LEVELS` calls may use up to that many times the CPU limit
  before the outer call ends; what it used is charged); the logs of every call are kept under the one log limit, the outer
  call's first; a nested result is under the same result limit. Running out
  anywhere ends the outer call as running out of its own limit does
  (`provider_error`). Memory is the service's, one heap for every library
  of the clax. The usage reported and charged is the chain's: every call's
  CPU, and the service's memory, on the outer call's pack's line.
- **Journaled** under the outer call, as the library's `db` calls are, so a
  replay answers it from the journal and the other library does not run again.
- **Depth.** A chain of such calls is at most `clax_pack::PLACE_LEVELS`
  deep, fixed by the journal's places, not a setting. `clax pack check` and
  a publish refuse a pack from which a chain of dependencies is deeper
  (`dependency_too_deep`, section 11), so no run meets one; a call past it
  would reject `provider_error`.
- **A dependency's failure.** A call of another pack's library that fails
  `provider_error` rejects with that code, which the caller may catch; not
  caught, the caller's call settles `provider_error` too (8.8).
- **Bound together.** A pack's hash covers the hashes of the packs it
  depends on (section 10), so a change to one changes the hashes of those
  that depend on it. The store records, at publish, the hashes of the packs
  each pack depends on (9.1), and a run binds a pack with the packs it
  depends on as the same version carries them.
- **In a test** (section 7), a dependency is answered by that pack's library
  from the same version, on the same scratch store.
- **Agents are unchanged.** An agent's `allow` names its own pack's
  operations only (5.3). A dependency widens what a library may call, never
  what an agent may.

### 8.11 A library called by the clax's own page

The clax's own page may call a pack's library directly, so a function the
page and a run both need is written once.

```js
const board = (await claude.pack?.("board")) ?? null; // null where packs are not available
if (board) {
  const card = await board.move("c1", "Doing");
  const columns = await board["columns.list"]();
}
```

- **What `claude.pack(name)` gives.** An object with one async function per
  library operation of the pack, under its name below the surface (8.1); a
  pack whose library answers nothing gives an object with no functions.
  Clax serves the library to the page as a module whose default export
  runs one call: S′ of 8.4 inside an async function whose parameter is
  `clax`, and a call line that takes the operation and its arguments from
  that function's `arguments` (`clax_pack::page_module`), made of
  `packs/<name>/lib.js` of the version the page is, at an address that
  names the SHA-256 of its text. It resolves `null` for a name that is not
  a pack of that version, where the page cannot load the module or the
  module of a pack it depends on (8.10), and where
  the page's host does not offer packs (a Clax whose bridge has no
  `claude.pack`: hence `claude.pack?.(name)`). A draft preview has no
  bridge, so no `claude.pack`.
- **The same `clax`.** The library sees the `clax` of 8.5: the four reads,
  `db.batch` and `clax.error`. Reads carry versions, and a batch is pinned
  to the versions read and all-or-nothing, as in a run: an unpinned `set`
  creates its document and is `conflict` where it exists, never
  last-writer-wins. Inner calls are made as the sandbox's engine makes
  them: counted, their arguments' JSON measured in UTF-8, sent one at a
  time once the library waits, and never once its body has settled.
  Arguments and results are checked against the surface as in a run, and a
  failure rejects with an `Error` whose `code` is the code of 8.8 (and, for
  a batch entry, `op` and `path`). `db.collections()` lists the collections
  the viewer may read that `needs` covers. A dependency's
  `clax.<pack>.<operation>` (8.10) is answered by that pack's library from
  the version the page is (it runs the hashes that version carries, never
  another), loaded with the pack, in a call of
  its own one level below, under 8.10's rules: its own `needs` and one
  write, the caller's one write spent by a call of an operation not tagged
  `@read`, nothing written below an operation tagged `@read`, the 9.4 rule
  for every pack of the chain, its inner calls under the one limit, and a
  chain at most `PLACE_LEVELS` deep.
- **What differs from a run.** It runs in the page, as the viewer, at the
  viewer's level under the clax's own db rules; there is no sandbox, no
  journal and no run. A document the viewer may not read or write is
  absent: a read answers `null` or leaves it out, and a batch entry on it
  fails `not_found`. A request the site does not answer ends the call
  `unavailable`, retryable, whatever the operation declares (and
  `unknown_outcome` once its batch was sent). `needs` and the one-write
  rule are still applied, as a check on the author and not as a wall: the
  page's own `db` can write the same collections. The library shares the
  page's globals: state may outlive a call, and `fetch`, `document` and
  `window` exist, where a run's library service has none, and each call
  runs the library's top level again, where a service runs it once.
  The clock and `Math.random` are the browser's, not frozen. A run's call,
  argument and result limits hold (8.9); its CPU, memory and log limits do
  not. Having `fetch` is not being able to wait for it: a library may
  await its `clax` calls and promises settled in the same task, and once
  it has run all it can with no `clax` call queued or out, the call ends
  `provider_error` ("the script awaited a promise that never settles"),
  so awaiting `fetch`, a timer or an event fails. Whether its tests passed on this build (9.1) is not checked: the
  page runs the pack its own version carries. A page whose pack is another
  hash than the one the clax's current version carries, whose `data` is
  lower, gets `forbidden`, reason `pack_data_changed`, for its batch: the
  rule of 9.4 a run's write is held to. The site only computes it, as the
  pack's `pack_data_changed` the page reads when it loads the pack, once
  per page load (`claude.pack` is memoised): a version published after the
  page loaded is not seen until it reloads. The page's runtime refuses the
  batch, and the site's document routes do not apply the rule. While the
  current version has no pack of that name, 9.4 names no newer shape, so a
  page at any `data` writes.
- **What the library must not assume.** Nothing outside 8.5: no DOM and no
  browser API, so that the same file runs in both places.

### 8.12 The page answers page operations and starts agents: `bot`

The operations a pack's manifest gives the page (`page`, and every
operation tagged `@waits`, 2.1) are answered by an open page of the clax,
and the page may start the clax's agents, through the capability `bot`
(`web/contract/clax-extensions.d.ts`, `ClaxExtensions.Bot`;
`docs/contract.md`, "The `bot` capability").

- **Declared and approved.** `clax.json` declares the capability `bot`
  beside its packs, as in:

  ```json
  {
    "capabilities": { "db": {}, "bot": {} },
    "bot": { "packs": ["board"] }
  }
  ```

  `capabilities.bot` is `{}` (or `{"pays": "viewer"}`, the same); the
  top-level `bot` lists the packs (1.1). A page that reads or writes the
  clax's documents itself (`await claude.use("db")`) needs `db` declared,
  as any page does, whatever its packs' libraries need. It is gated as `sample` is:
  it waits for the owner's approval, and a version that changes who pays
  waits again. `await claude.use("bot")` resolves `null` until then, for
  every viewer but who answers for the clax (below). `{"pays":
  "author"}` is accepted and waits for approval, but its `start` is
  refused `author_pays_unavailable`: no meter bounds an author's budget.
- **`serve(handlers)`** answers the page operations of the clax's packs
  for the runs of this page's viewer, keyed by dotted name
  (`"board.selection"`). The page registers once for each pack it gives
  handlers for; a handler for an operation the page does not answer is
  refused `not_page_operation`. A call goes to the viewer's open page of
  the clax that served last, and only to one registered at the run's pack
  hash. A handler is given the call's arguments, then `{key, run, op}`.
  A write's or an effect's handler runs only once the site has taken the
  page's `accepted` for it, so it runs at most once, and a page gone
  without answering leaves the call `unknown_outcome`; a read's handler
  may run more than once. A handler that throws an `Error` whose `code`
  the operation declares answers that error; anything else is judged as
  an outside host's undeclared answer, `invalid_result`. With no page
  open, a read is `unavailable` and a call tagged `@waits` parks the run
  until the step's start plus its wait limit, or until a page registers.
  So a page calls `serve` before it starts a run whose agent calls a page
  operation: a read, write or effect the run sends before the page has
  served answers `unavailable` (`crates/clax-bot/src/page_calls.rs`).
- **`start(agent, request, {allow?})`** starts `<pack>/<agent>` or
  `clax:agents/<name>` as a run of 5.5 and 6.5, acting for the viewer,
  narrowed by `allow`, holding nothing of Clax's own surface. It names no
  long-lived state (`kept_not_for_pages`, 13.2). A variant is started
  through the one pack the page has registered: with none or several,
  `invalid_argument`. It resolves a run handle: `id`, `on("step" |
  "parked" | "resumed", f)`, `done` (the kind's result, or an `Error`
  whose `code` is `gave_up`, `stopped`, `cancelled` or `failed`) and
  `cancel()`.
- **Who.** Who answers for the clax alone: on a person's own Clax its
  owner; on a hosted one the clax's maker, who stands there where the
  owner stands (the instance's admin only at a clax they made). Any other
  viewer is refused `owner_only`, and their registrations and runs are
  theirs alone. A person's pages hold at most 8 registrations, across
  every clax (429 `too_many_registrations`); the pages' hub bounds none
  in all, so a person at theirs refuses no one else. A start is held to the agent's start level as every start
  is (5.6), which who answers for the clax always meets. A viewer who
  meets an agent's level starts it through the API or `agent_start`, not
  yet from the page: that waits for the viewer's own consent to spend
  their credits, kept by the server. The routes are the site's alone (`/_clax/api/bot/pages`,
  `…/bot/pages/<registration>/serve`, `/_clax/api/bot/runs`,
  `…/bot/runs/<run>`, `…/bot/runs/<run>/cancel`), on a native daemon and
  the hosted Worker alike; the Worker's registrations, in its object's
  memory, are forgotten when the object is evicted, as a daemon's are
  when it restarts, and the page registers again.

---

## 9. Binding, tests and data versions

What an author can observe of a pack's life after it is published. None of it
is checked by the validator; all of it is keyed by the pack's hash
(section 10).

### 9.1 Binding

A pack is part of the clax's source, as its page's files are: it needs no
approval, and publishing a version is all that puts it to use. A version
whose only changes are under `packs/` is a version like any other. A version
whose pack fails its tests is never published (9.2).

- **What a new run binds.** A new run (a thread run, a run of a pack's
  agent, a page's registration, an eval's trials) binds the pack of the
  clax's current version, and only when its cases passed on this build of
  Clax (`clax_core::packs::Bindable`): one whose tests failed here is
  refused 400 `tests_failed` (a thread run leaves it out, naming
  `tests_failed`), and one whose tests have not passed here (none run on
  this build yet, or undecided) 409 `tests_inconclusive` (a thread run leaves it out,
  naming `tests_inconclusive`). With no result kept on this build, that
  refusal starts its tests in the background, once however many requests
  ask, and the same request passes once they pass; with an inconclusive
  result kept, no request runs them again, only the clax's next publish
  (the same files included): fix the pack's cases and publish again (9.2).
- **What a run holds.** A thread run holds every operation the pack's
  library defines. A run of a pack's agent holds what its `allow` names,
  narrowed as 5.1 and 6.5 say. Page operations are answered by the page
  (8.12).
- **A run keeps its pack.** A run pins the pack hash it started with and
  keeps using it until it ends (9.3), whatever versions are published
  meanwhile, a version without the pack among them; it writes only as 9.4
  allows.
- **What the store records at publish.** For each version and pack, what
  binding needs, derived from the version's files: the library's
  operations, the hashes of the packs it depends on, and the pack's file
  texts by hash (`cases/` excluded), which a skill read (4.4) and a resumed
  run read (`crates/clax-store/src/pack_runs.rs`, `pack_versions` and
  `pack_texts`). A hidden draft's runs bind no pack.
- **Checked on every call.** A library call, and a skill read, checks that
  the run's person may still reach the clax, and that a version of the
  clax carries the hash the run pinned: narrow their share of it and the
  next call of a run in flight, parked or not, answers `forbidden`.
  Answers already journaled stay.
- **Deleting the clax** asks every ClaxBot run of the clax that has not
  ended to stop (its thread runs, its agents' runs, runs its page started,
  its evals' trials), in the delete's own transaction, as cancelling a run
  does (`stopping`, a `bot.cancel` record); the delete tells their
  drivers. A stopped run still reads back, its steps and audit with it.

`GET /api/artifacts/<id>/packs` (`docs/contract.md`) answers, for whoever
may read the clax's files, each pack of the current version (its name,
hash and Pack API version, its cases' result on this build and whether it
binds and why not, `needs`, operations, the packs it depends on, its
agents, each with who last wrote its words (`words_by`: the version that
last changed its agent file or its words file, and whether a person, a
person's agent or a ClaxBot run published it), and its files) and each
older pack that unended runs still use, with how many. A start's answer
carries the started agent's `words_by` too: words a ClaxBot run wrote are
the system prompt of every run of the agent, so whoever starts one is told,
and nothing is held for it. The
Clax shell's Inspect page shows it in its Declares part, and its Files part
compares any file between two versions, so a pack's change is read as an
ordinary file diff.

### 9.2 Tests

A version is published only when its packs pass. A publish that carries a
pack runs that pack's library tests (section 7) before it accepts the
version.

- **Proposed, then published.** A publish that brings a pack in or changes
  it, with no decided result on this build, is a *proposed version* (a
  candidate, docs/superpowers/specs/2026-12-03-proposed-versions-design.md):
  its files are kept apart from the clax's versions while its tests run,
  outside everything else the clax is doing, and it becomes the next
  version when they pass and the version it was based on is still the
  current one (else it is refused, `conflict` when another version came
  first). The clax's current version, page and pack, keeps serving
  meanwhile. Whoever published sees it above the current version while it
  checks, and a refused one with its reason and first failing case. A
  publish through the API waits for the outcome and answers as below; one
  sent with `Prefer: respond-async` is answered 202 with the candidate at
  once. A ClaxBot run's `draft.publish` waits too: the run is parked while
  the tests run, holding no isolate, and its script is answered the version
  or the refusal below. A version with no new or changed pack to test is
  published at once.

- **Refused with the failures.** If a test fails, the publish is refused with
  `tests_failed`, naming each failing case, what was expected and what came
  back, and the documents' difference. Whoever published fixes the pack and
  publishes again. The previous version stays the artifact's current one,
  page and pack together.
- **Failed, inconclusive.** Only an assertion that does not hold is a
  failure. A test that runs out of CPU or memory is run once more; if it
  still cannot be decided it is inconclusive. So is a test not started when
  the suite's time is spent: the publish's own deadline less the longest
  two attempts of one test may take (its CPU limit times the sandbox's
  watchdog factor), so the publish answers before its deadline. A version
  with an inconclusive test is refused `tests_inconclusive`, which says why.
  Nothing accepts undecided tests: the person fixes the case or the
  library, or publishes again when the suite can be decided (a publish
  runs again a pack whose kept result is inconclusive or absent). A busy
  machine can delay a publish and never fail a pack.
- **Drafts are versions:** their packs' tests run too, which is how an
  agent sees a failure before it publishes the app.
- **Who pays.** Test compute is metered like any other compute: each
  pack's cases' compute, measured as a library call's (8.9), is charged
  on the pack's tests line `tests.compute.<pack>`
  (`clax_store::credits::tests_line`; priced as `tests.compute`, else as
  `script.compute`) to the suite's payer (`clax_core::packs::Payer`).
  A pack the version brings (new, or changed by it) is judged for the
  version and paid for by the person a publish acts for (an agent
  publishes for its person); for a ClaxBot run's `draft.publish`, that
  run on its step; for a version Clax makes itself, whoever answers for
  the clax (on a hosted Clax its maker, on a person's own the owner). A
  payer whose week's credits are used up is refused `credits_exhausted`
  before any case runs, and the version is not published. A pack the
  clax's current version carries, unchanged by the publish, whose kept
  result on this build is undecided or missing, runs again at each
  publish, charged to whoever answers for the clax, never to another
  person who published; when they cannot be charged it is not run, the
  version publishes and the pack stays undecided and unbound. A ClaxBot
  run's `draft.publish` does not run it either, in the same way. Its
  result never refuses the version. The one background suite a new build starts (9.1) is charged
  to whoever answers for the clax; when they cannot be charged it is not
  started and the next request that finds no result tries again. On a
  person's own key the charge follows the line's `applies`, as a library
  call's does. A decided kept result runs nothing and charges nothing.
  `clax pack test` runs the cases in
  the developer's own process and charges no one.
- **The refusal.** `tests_failed` (400) when a case failed;
  `tests_inconclusive` (409) when none failed and one could not be
  decided. Its message names each pack and the cases that did not pass
  (`packs/board: 1 of 2 tests failed (move-to-doing)`), and its error
  object lists them under `packs`: `{pack, hash, build, passed, total,
  cases, more?}`, each case `{name, test, status, why?, expected,
  got, documents: {missing, unexpected, differ: [{path, expected, got}]},
  logs, cut?}`. Each value, message and log line is cut to 4 KiB
  (`clax_pack_run::MESSAGE_BYTES`; a value over it is its JSON text, cut,
  in a string ending `…`), the whole to
  `clax_server::pack_tests::DETAIL_BYTES`; what is left out is counted in
  `more` (cases) and `cut` (a case's documents and logs). A ClaxBot
  script's `draft.publish` gets the same code, `tests_failed` or
  `tests_inconclusive` (both declared by the operation, so a script can
  catch either by `e.code`), its text the code, the message,
  then a line for each case (`board/move-to-doing: expected result {…}, got
  result {…}; differs cards/c1: …`), cut to
  `clax_bot::host::PACK_REFUSAL_BYTES`; a pushed commit's
  `version.push_refused` record keeps the code and the cases that fit in
  `clax_store::pushes::PUSH_REFUSAL_DETAIL_BYTES`. A version refused by
  the static checks of section 11 is 400 `invalid_pack`, its error object
  listing `refusals: [{file, place, code, message}]`; `draft.publish` gets
  it as `invalid` in the same way.
- **Kept by hash, API version and Clax build.** A result is kept under
  `(pack hash, Pack API major.minor, Clax build)`, so a publish that carries
  an unchanged pack does not run its tests again on the same build. The
  build is Clax's version, the revision of what a library observes (raised
  with any change to the sandbox's prelude, settlement or the `db`
  operations' checks) and the engine: `<Clax version>+lib.<revision>+<engine>`,
  the revision `clax_pack_run::LIBRARY_RUNTIME` (`clax_pack_run::build_key`). A failed result is kept as it is; an
  inconclusive one is run again by the next publish of a version that
  carries the hash, a republish of the same files included, never by a
  request for a run.
  Results no version references on the current build are pruned to the
  newest `clax_server::pack_tests::KEPT_UNCARRIED`, in the order they were
  kept.
- **Where they run.** On a native daemon, a person's own Clax or a hosted
  one, in the sandbox its ClaxBot scripts run in, under that sandbox's
  limits. On the hosted Worker, in
  its Worker Loader sandbox (a fresh library service, one V8 isolate, for
  each case), under the same
  limits, inside the publish's own request. Each case's isolate counts
  against the share of the instance's isolates in flight of the person
  who pays for the suite (`clax_pack_run::run_cases_for`; a suite run for
  no one draws on one share kept for all such suites;
  `crates/clax-worker/src/sandbox/budget.rs`: 3 for each run
  `per_person_concurrency` lets a person have at once), and
  waits its turn while that person holds their share or all 10 are
  taken; a case a ClaxBot script's `draft.publish` runs takes the slot
  that script reserved for it (`Script::publishes`). Its results are kept under its
  own engine's build (`workers-v8`), which no QuickJS build reads, nor the
  other way round. A build with no sandbox
  (Android, iOS, or `native-sandbox` off) decides no
  case, so a version whose pack has a library test is refused
  `tests_inconclusive` there, every time: such a build publishes packs
  with no library test only.
- **Hosted Clax.** A native daemon in hosted mode checks, tests, records
  and binds packs as a local one does, its clax's maker in the owner's
  place. The Worker checks and tests a version's packs as a local Clax
  does, and the page's `packs/<name>` routes
  answer as a local Clax's. Its runs bind their clax's packs as a local
  daemon's do, their libraries run in its Worker Loader sandbox (8.9 says
  how they are metered there); a page operation goes to the open page
  through its pages' hub, whose deadlines its alarm keeps. A store with no check
  refuses every version whose `clax.json` lists packs, 400
  `packs_unavailable`
  (`clax_core::packs::packs_unavailable`). Its `packs` read lists no
  pack.
- **A new Clax build.** Results are kept per build, so a new build has none
  for the packs of the clax's current version. Nothing runs when it
  starts. A current version's pack binds into no new run until its tests have passed on this build: until
  then new runs leave it out (`tests_inconclusive` among the packs left
  out), and a start of its agents and a page's registration for it are
  refused 409 `tests_inconclusive`, which the same request may pass once
  they do. The first of those requests that finds no result there starts
  its tests in the background (once for each hash and build, however many
  requests ask, under the same time as a publish's); a request that comes
  while they run starts nothing. A result kept inconclusive there is not
  run again by any request: new runs leave the pack out and a start is
  refused 409 `tests_inconclusive`, saying its cases must be fixed and the
  pack published again; the clax's next publish runs them again, the same
  files included.
  A hash whose tests then fail on this build binds into no new run there:
  new runs leave it out (`tests_failed`; a start of its agents and a page's
  registration for it are refused 400 `tests_failed`), until a version
  whose packs pass is published. Only that hash is refused: a version that carries
  a pack at the hash the clax's current version carries is not tested again
  for it, so the clax still takes versions (page edits, restores, forks)
  that leave the pack unchanged. Runs already bound keep their hash. The
  Worker does as a local Clax does. Running the tests before an
  upgrade is taken is later work: no upgrade path runs anything before the
  new build starts.

### 9.3 Runs pin what they started with

A run records the artifact, the version, and each pack's hash, and keeps the
pack's files in its own content, so a parked run resumes after the clax is
republished, and its library goes on being given the Pack API version its
pack names.

### 9.4 `data`: when the stored shape changes

Documents have no schema, and a new library meets what an old one wrote.
`data` (2.1) tells Clax which hashes write the same shape:

- A run on an older hash whose `data` is lower than that of the pack in
  the clax's current version may read and may not write. Its library's `db.batch` answers `forbidden`
  with the reason `pack_data_changed`, so a run parked on the old library
  cannot write the old shape over the new one. Its reads go on.
- A run on a hash whose `data` equals the current version's pack's writes
  as before.
- Clax never migrates documents and never adds a field to them. A library
  reads every shape written since the oldest `data` still present in the
  documents, and upgrades a document when it writes it. A library test may
  seed documents of an older shape to prove it.

---

## 10. The pack hash

Runs, test results and the store's records name a pack by its hash. Two implementations agree on it
so:

1. Take every file of the pack. After validation (1.2) these are regular
   files only, every path ASCII, every file UTF-8 with line feeds only, no
   byte-order mark and no carriage return.
2. For each file, `P` is its path relative to the pack's directory, segments
   joined by `/`, with no leading `./` (`agents/groomer.json`), and `D` is the
   SHA-256 of its bytes exactly as stored, in 64 lowercase hex digits.
3. Sort the files by `P`, comparing bytes (for ASCII paths, the order of
   `LC_ALL=C sort`).
4. The listing is, for each file in that order, `D`, two spaces, `P` and a
   line feed: the format of `shasum -a 256`'s output. A pack with
   dependencies (`needs.packs`, 8.10) has, before its files' lines, one line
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
No Unicode normalisation is applied to contents; paths are ASCII.

The hash covers `pack.json` (so the Pack API version), the surface (so the
pack's name), the library, every skill, agent, case and referenced text file.
It does not cover `clax.json` or anything outside `packs/<name>/`. Directories
are not listed: a directory with no file is not part of the pack.

The listing can be made with standard tools:

```text
cd packs/board
{
  # A pack with dependencies (needs.packs) first lists each, in the byte
  # order of their names: its pack hash's hex, two spaces, `@` and its name.
  # The board has none; `sprints`, depending on it, would print here:
  #   printf '%s  @%s\n' "<the board's hash, hex>" board
  find . -type f | sed 's|^\./||' | LC_ALL=C sort |
    while read -r p; do printf '%s  %s\n' "$(shasum -a 256 "$p" | cut -d' ' -f1)" "$p"; done
} | shasum -a 256
```

---

## 11. Every refusal, in the order a validator checks

A publish that carries packs, and `clax pack check`, run these checks. A
publish refused by them is 400 `invalid_pack`, its error object listing
each refusal under `refusals`; a Clax that cannot check packs (a store
with no check installed; every Clax installs one today) refuses the
version `packs_unavailable` before any of them (9.2). Each
refusal names the file (its path from the clax's root, such as
`packs/board/agents/groomer.json`), the place in it (a JSON Pointer such as
`/needs/db/read/2`, or a line of `lib.js` or `surface.d.ts`), and what is
wrong, showing any value it quotes cut short and escaped.

The validator reports every refusal it finds, up to `Settings::refusals` (1.5), then
how many files have a refusal it leaves out. Within one file it stops at that file's
first refusal. A check that needs an earlier stage's result is skipped when
that stage failed: no answerer, skill, agent or case of a pack is checked
when its `pack.json` or surface fails. C14 and C15 read the other pack's
surface and `page`, so every surface is read (D) before them, and a
dependency on a pack whose surface is refused is not checked. E1 and E2
refuse `pack.json`, E3 to E8 `lib.js` and E9 `surface.d.ts`.

| # | Code | Refused when | The message names |
|---|---|---|---|
| **A** | | **The clax** | |
| A1 | `invalid_field` | `clax.json`'s `bot.packs` is not an array of strings, or a publish refuses `clax.json` (`clax_core::manifest::read`, `clax_core::capabilities::validate`: a member it does not have, a `bot` without `packs`, a declaration it refuses). A key given twice is refused here `invalid_json`, though Clax's reader takes the last | The member, or the reader's message |
| A2 | `duplicate_entry` | A name is listed twice in `bot.packs` | The name |
| A3 | `invalid_name` | A listed name breaks the pack grammar (1.3) | The name, the grammar |
| A4 | `missing_pack` | A listed name has no directory `packs/<name>/` holding a file | The name |
| A5 | `unlisted_pack` | A directory under `packs/` is not listed | The directory |
| A6 | `too_many_packs` | More packs than `Settings::packs` (7); the packs listed past the limit are not checked | The count, the limit |
| **B** | | **A pack's files** | |
| B1 | `unexpected_file` | A path breaks 1.2's path rules (a segment starting with `.`, a character outside the set, too deep), or a file or directory is in no place the layout has, or a `.json` file outside `skills/`, `agents/`, `cases/` and the root's `pack.json`, or a path is not a regular file (a symbolic link) | The path |
| B2 | `missing_file` | `pack.json` or `surface.d.ts` is missing | The file |
| B3 | `invalid_name` | An entry's file name breaks the skill, agent or case grammar | The path, the grammar |
| B4 | `too_large` | A file is over its size limit (1.5) | The path, its size, the limit |
| B5 | `not_text` | A file is not UTF-8, starts with a byte-order mark, or holds a carriage return or a control character other than tab and line feed | The path, the line, the byte's code |
| B6 | `hidden_character` | A file holds a character `clax_surface::hidden` refuses | The path, the line, the code point (never the character) |
| **C** | | **`pack.json`** | |
| C1 | `invalid_json` | It is not JSON, or an object repeats a key | The line |
| C2 | `invalid_field` | The document is not an object | The pointer `""` |
| C3 | `missing_field` | `clax_pack` is missing | The member |
| C4 | `invalid_version` | `clax_pack` is not `major.minor` (2.3): three parts, a suffix, a leading zero, not a string | The value, "write major.minor" |
| C5 | `unsupported_version` | The major is not spoken, or the minor is higher than this Clax has (2.3). Reuses `CODE_UNSUPPORTED_VERSION`, `wire.rs` | The version; the versions this Clax speaks; for a minor, the Clax version needed |
| C6 | `unknown_field` | A member the named version does not have | The pointer |
| C7 | `invalid_field` | A member of the wrong type, `null`, a `data` out of range, or a `page` entry, a key of `needs.packs` or an operation it names that breaks its grammar (2.2) | The pointer, the type expected |
| C8 | `invalid_path` | A `needs.db` pattern breaks the grammar of 3.1 | The pointer, the pattern |
| C9 | `private_path` | A pattern starts with `data/users` | The pointer, the pattern |
| C10 | `duplicate_entry` | A pattern repeated in one list, or a name repeated in `page` | The pointer |
| C11 | `too_large` | More patterns in a list than `Settings::patterns` | The list, the limit |
| C12 | `unknown_pack` | A key of `needs.packs` is not a pack listed in `clax.json` | The pointer, the name |
| C13 | `dependency_cycle` | A pack names itself in `needs.packs`, or the dependencies form a cycle | The packs of the cycle, in order |
| C13 | `dependency_too_deep` | A chain of dependencies from the pack passes through more than 4 packs (`clax_pack::PLACE_LEVELS`) | The first dependency of the first such chain, and that chain to its fifth pack |
| C14 | `unknown_operation` | `needs.packs` names an operation the other pack does not have | The pointer, the name |
| C15 | `not_library_operation` | `needs.packs` names an operation the other pack's page answers | The pointer, the operation |
| C16 | `missing_capability` | `needs.db` names a pattern and `clax.json` declares no `db` capability (2.1), as the capabilities' validator reads it. `{"db": null}` never reaches this step: the validator refuses it, so the check stops at A1 `invalid_field` | The pointer `/needs/db`, the capability |
| C17 | `dependency_refused` | A pack that passed its own checks depends on a pack that is refused, or that is in a cycle of others | The pointer `/needs/packs/<pack>`, the pack |
| **D** | | **`surface.d.ts`** | |
| D1 | `reserved_name` | The pack's name is reserved (1.3). Checked on the directory's name before the file is read: the surface crate refuses a surface of a reserved name itself, as `invalid_definition` | The name, why it is reserved |
| D2 | `invalid_definition` | It does not read as a host's surface in the notation of 1.6 (`clax_surface::parse` and its checks, as `Author::Host`). Reuses `CODE_INVALID_DEFINITION`, `wire.rs` | The surface crate's message and line |
| D3 | `name_mismatch` | Its `declare const` name is not the directory's. Reuses `CODE_NAME_MISMATCH`, `wire.rs` | Both names |
| **E** | | **Who answers** | |
| E1 | `unknown_operation` | A `page` entry names no operation of the surface | The pointer, the name |
| E2 | `page_lists_waits` | A `page` entry names an operation tagged `@waits` | The pointer, the operation |
| E3 | `missing_file` | The library answers an operation and there is no `lib.js` | The operations |
| E4 | `unexpected_file` | There is a `lib.js` and the library answers no operation | `lib.js` |
| E5 | `library_syntax` | `lib.js` does not parse as a module, or holds an early error of strict code 8.3 lists. `too_large` at this step when the system will not give the stack its parse needs (8.3) | The parser's message, the line |
| E6 | `library_module` | `lib.js` uses module syntax 8.3 refuses, HTML-like comments included | The construct, the line |
| E7 | `missing_export` | A library operation has no export of its name below the surface | The operation |
| E8 | `unexpected_export` | An export names no library operation (or one the page answers) | The export name, the line |
| E9 | `library_content` | A library operation's result type holds `Content` or `Image`, written there or in an interface it reaches, which a library cannot make. A refusal of `surface.d.ts` | The operation |
| **F** | | **Each skill** | |
| F1 | `invalid_json` | Not JSON, or a key repeated | The line |
| F2 | `unknown_field` | A member 4.1 does not name | The pointer |
| F3 | `missing_field` | `description`, `about` or `text` is missing | The member |
| F4 | `invalid_field` | A member of the wrong type, `null`, an empty `about`, a `description` that is not one line | The pointer |
| F5 | `invalid_pattern` | An `about` entry does not parse as a `Pattern` | The pointer, the parser's message |
| F6 | `duplicate_entry` | An `about` entry repeated | The pointer |
| F7 | `pattern_matches_nothing` | An `about` entry matches no operation of the pack | The pointer, the pattern |
| F8 | `invalid_reference` | `text.file` breaks 1.4 | The pointer, the path |
| F9 | `missing_reference` | `text.file` names no file of the pack | The pointer, the resolved path |
| F10 | `too_large` | The description or the text is over its limit | The pointer, the size, the limit |
| F11 | `too_many_skills` | More skills than `Settings::skills` | The count, the limit |
| **G** | | **Each agent** | |
| G1 | `invalid_json` | Not JSON, or a key repeated | The line |
| G2 | `unknown_field` | A member 5.1 does not name, here or in `limits` | The pointer |
| G3 | `missing_field` | `kind`, `allow` or `words` is missing | The member |
| G4 | `invalid_field` | A member of the wrong type, `null`, a bad `model` name, a limit out of range | The pointer |
| G5 | `unknown_kind` | `kind` is not a kind of the surface | The kind; the kinds there are |
| G6 | `invalid_pattern` | An `allow` entry does not parse | The pointer, the parser's message |
| G7 | `duplicate_entry` | An `allow` entry repeated | The pointer |
| G8 | `pattern_matches_nothing` | An `allow` entry matches no operation of the pack | The pointer, the pattern |
| G9 | `invalid_reference` | `words.file` breaks 1.4 | The pointer, the path |
| G10 | `missing_reference` | `words.file` names no file | The pointer, the resolved path |
| G11 | `too_large` | The words are over their limit | The size, the limit |
| G12 | `too_many_agents` | More agents than `Settings::agents` | The count, the limit |
| **H** | | **Each case** | |
| H1 | `invalid_json` | Not JSON, or a key repeated | The line |
| H2 | `reserved_field` | A member reserved for a later version (7.5) | The member, "reserved for evals and replays in a later minor version" (from 1.1, "for replays") |
| H3 | `unknown_field` | Any other member 7.1 or 7.3 does not name, or for an eval (1.1) 7.7, at any depth | The pointer |
| H4 | `missing_field` | `test` or `expect` is missing, or `expect` has neither `result` nor `error`; of an eval (1.1), `eval`, `request` or `expect`, a page answer's `op`, or both its `answer` and `error`, or an assertion's `collection` or `count` | The member |
| H5 | `invalid_field` | A member of the wrong type, `null`, or both `result` and `error`; of an eval (1.1), an `eval` that is not `<pack>/<agent>`, a matcher of 7.7 broken, a page answer with both `answer` and `error`, a count, `trials`, `pass` or `steps.max` out of range, `pass` above `trials`, no tier | The pointer |
| H6 | `unknown_operation` | `test` names no operation of the pack | The name |
| H7 | `not_library_operation` | `test` names an operation the page answers | The operation |
| H8 | `invalid_path` | A seeded or expected collection path, or document ID, breaks its grammar | The pointer |
| H9 | `invalid_document` | A seeded or expected body is not a document the store takes (7.2) | The pointer, the store's message |
| H10 | `invalid_args` | `args` fails the operation's `check_args` | The surface crate's message |
| H11 | `invalid_result` | `expect.result` is not a value of the operation's result type | The surface crate's message |
| H12 | `undeclared_error` | `expect.error` is not a `@throws` code of the operation, `conflict`, `forbidden`, `invalid_result` or `provider_error` | The code, the codes allowed |
| H13 | `unknown_agent` | An eval's `eval` names no agent of this pack (1.1) | The agent; the pack's agents |
| H14 | `invalid_request` | An eval's `request` is not a value of its agent's kind's request type (1.1) | The surface crate's message |
| H15 | `not_page_operation` | A page answer's `op` names no operation of the pack, or one its library answers (1.1) | The pointer, the operation |
| H16 | `invalid_reference`, `missing_reference`, `invalid_document` | An eval's `fixture.file` breaks 7.7's path rules, names no file of the pack, or names one that is not a store of 7.2's shape whose documents the store takes (1.1) | The pointer, the path; the place in the file |
| **I** | | **The whole pack** | |
| I1 | `unexpected_file` | A text file under `skills/` or `agents/` that no entry references, any non-entry file under `cases/` but a fixture's file, or a fixture's file no eval names (1.1) | The path |

Four refusals share a row's step with another code: a `clax.json` that is
not JSON is refused `invalid_json` at A1; a skill's description or text, or
an agent's words, written inline and holding a character
`hidden_character` refuses (5.4) is refused so at F4 or G4; a file
reference to an empty file is refused `invalid_field` at F9 or G10; and a
file directly in `packs/` is refused `unexpected_file` with B1. A text file
under `skills/` or `agents/` is held at B4 to the limit of a skill's text or
an agent's words, so F10 and G11 hold text written inline. I1 is checked for
`skills/` and for `agents/` only when every entry there was read without a
refusal, since a refused entry's reference is not known, and for a fixture's
file only when every case was.

An eval (1.1) shares steps with other codes too: at H5, a tier given twice
is `duplicate_entry`, and an `expect.calls` pattern that does not parse or
is given twice is `invalid_pattern` or `duplicate_entry`; at H8 and H9 an
inline `fixture` and each assertion's `collection` are checked as a seed is;
H10 and H11 check a page answer's `args` (`invalid_args`) and `answer`
(`invalid_result`), each only of an operation the page answers. A fixture's
file is held to B4 to B6, and to the case file's size limit, only once its
pack is known to name 1.1 or later; in a pack that names 1.0, or whose
`pack.json` is refused, it is refused at B1 as 1.0 refuses it.

Not checked here, because the files cannot decide them: whether the tests
pass (the publish runs them before it accepts the version, 9.2); whether the
person may reach its collections (on every call, `forbidden`, 9.1); whether an agent's tier exists and its limits
fit this Clax (at run start, `invalid_settings`); whether there are credits
(at every step).

### 11.1 A write to `clax:agents` (section 6)

Checked on every write, from any writer. The write is refused with the
store's invalid-argument error, whose message starts with the code.

| # | Code | Refused when | The message names |
|---|---|---|---|
| V1 | `invalid_path` | The write names a collection below `clax:agents` | The path |
| V2 | `invalid_name` | The document's ID breaks the agent-name grammar | The ID |
| V3 | `invalid_field` | The document after the write is not an object, or a member has the wrong type or is `null`, or `base` is not `<pack>/<agent>` | The pointer |
| V4 | `missing_field` | `base` is missing | The member |
| V5 | `unknown_field` | A member 6.2 does not name, here or in `limits` | The pointer |
| V6 | `invalid_pattern` | An `allow` entry does not parse | The pointer, the parser's message |
| V7 | `duplicate_entry` | An `allow` entry repeated | The pointer |
| V8 | `too_large` | `words` over its limit, or `allow` holding more patterns than an allow list may (`clax_surface::Limits::list`, 128) or a pattern longer than an operation's name can be | The size or count, the limit |
| V9 | `hidden_character` | `words` holds a character `hidden_character` refuses | The code point |

### 11.2 When a run starts

A start's refusals (`POST /api/artifacts/<id>/agent-runs`, `docs/contract.md`,
"Runs of a pack's agent", on every native daemon and the Worker, and the page's
`bot.start`, 8.12) are 400 but for S5's 409; `invalid_settings` is
also a registration's code there. Before them a start is refused 403
`not_permitted` (no person to act for: a viewer with no connection, a visitor), 400
`invalid_request` (the body, or a starter's `allow` beyond the bounds of an
allow list) and 400 `version_required` (a person or a person's agent starts
a variant without the `version` they read; the owner and the owner's agents
may leave it out and are given the current one); after them, 403
`not_permitted` below the agent's start level (5.6), 400
`invalid_name` or 403 `forbidden` for a `kept` the start may not use
(13.2, 13.8), the refusals any run's start has (`no_flag`,
`credits_exhausted`, `not_configured`, `model_not_priced`), and 429
`too_many_runs` (the starter has as many runs of the clax's agents that
have not ended as `clax_bot::bot_surfaces::HubLimits::runs_per_registration`,
counted for each person).

| # | Code | Refused when | The message names |
|---|---|---|---|
| S1 | `unknown_agent` | The agent, or a variant's `base`, names no agent of a pack of the clax's current version | The name |
| S2 | `agent_stale` | A variant's `allow` pattern matches no operation the base allows (6.5) | The variant, the patterns |
| S3 | `agent_widens` | A variant's `model` or a limit is above the base's, or its `start` below the base's (6.5) | The variant, the field, the base's value |
| S4 | `invalid_settings` | A tier this Clax does not have, or a limit beyond the environment's (5.5, 6.5). Reuses `CODE_INVALID_SETTINGS`, `wire.rs` | The agent or variant, the field, what this Clax allows |
| S5 | `stale_version` (409, with `current`) | A variant is at another version than its starter chose: written since (6.1). A variant deleted since, or one the starter cannot read, is S1 `unknown_agent`, as a missing one is | The variant, its current version |
| S6 | `tests_failed` | The base's pack, in the clax's current version, has its tests decided failed on this build of Clax (9.2): no new run binds it | The agent, the pack, its hash |
| S7 | `tests_inconclusive` (409) | The base's pack, in the clax's current version, has not passed its tests on this build of Clax (9.2). None run here yet: they are started in the background, and the same start passes once they pass. Kept inconclusive: nothing runs them again, and the message says to fix the pack's cases and publish it again | The agent, the pack, its hash |

A run already started on a major of the Pack API that is later retired ends
`failed` with the reason `pack_api_retired` (2.3).

A pack of the clax's current version whose tests have not passed on this
build of Clax is not bound into a new thread run: it is among the packs left out, with `tests_failed`
when they failed here and `tests_inconclusive` until they pass (9.2).

A version is refused when its packs' tests do not pass (9.2): `tests_failed`
(400) and `tests_inconclusive` (409), on every way a version is made.

### 11.3 When a library is called (section 8)

Not refusals of the validator, listed for one place to find them:
`invalid_args`, `forbidden` (outside `needs`, a person who
may no longer reach the clax, `pack_data_changed` for a write, and a write
while an operation tagged `@read` runs, 8.6), `one_write` (a second
`db.batch` in one call), `invalid` (a batch entry not pinned to the version
read), `conflict` (passed on, never retried), the store's own `not_found`,
`too_large` and `quota_exceeded`, `unknown_op` (an inner call of an
operation the library's `clax` does not have: not one of 8.5's, or not one
of the dependency's surface), `call_limit` (an inner call past the
`MAX_INNER_CALLS` a call's journal places), `script_finished` (in the page, an inner call made
once the library's body settled; in a library service, one made by code
left running while no call of its pack is in progress, 8.9: the engine
sends it nowhere), and the
settlements of 8.8: `invalid_result`, `provider_error`, `unavailable`,
`unknown_outcome`, `cancelled`, `replay_diverged`.

---

## 12. A complete example: the `board` pack

A kanban board. Cards are documents of `cards` (ID: the card's; body:
`title`, `column`, and `archived` when archived). Columns are documents of
`columns` (ID: the column's name; body: `position`, `wip_limit` when the
column has one, and `revision`, which a move into a limited column raises). The library answers `cards`, `move` and `columns.list`; the
page answers `selection` (listed) and `ask` (tagged `@waits`). One variant
narrows the pack's agent.

`lib.js`'s first comment, "one call of one operation per fresh sandbox",
predates the library service (8.4): a library's module is loaded once
each time the clax's service starts, and its calls share it. The comment
is kept as written, since the files below are pinned by their hash.

### `clax.json`

```json
{"capabilities": {"db": {}}, "bot": {"packs": ["board"]}}
```

### `packs/board/pack.json`

```json
{
  "clax_pack": "1.0",
  "needs": {
    "db": { "read": ["cards", "columns"], "write": ["cards", "columns"] }
  },
  "data": 1,
  "page": ["selection"]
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
  /** The IDs of the cards the viewer has selected now. @read */
  selection(): Promise<string[]>;
  /** Asks the viewer in the page. @read @waits @throws declined */
  ask(question: string, choices?: string[]): Promise<Instruction>;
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
interface Kinds {
  /**
   * The request is a task about the board, in the person's words.
   * @allow board.*
   */
  task(request: Task, message?: Followup): Outcome;
}
interface Task {
  ask: Instruction;
  cards?: string[];
}
interface Followup {
  ask: Instruction;
}
interface Outcome {
  summary: string;
  moved: string[];
}
```

### `packs/board/lib.js`

```js
// The board's library: one call of one operation per fresh sandbox.

// Every document of a collection, following the pages of db.list.
async function allDocs(collection) {
  const docs = [];
  let cursor = null;
  do {
    const page = await clax.db.list(collection, cursor === null ? {} : { cursor });
    docs.push(...page.docs);
    cursor = page.next_cursor ?? null;
  } while (cursor !== null);
  return docs;
}

function asCard(doc) {
  return { id: doc.id, title: doc.data.title, column: doc.data.column };
}

export async function cards() {
  const docs = await allDocs("cards");
  return docs.filter((d) => !d.data.archived).map(asCard);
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
  const limit = column.data.wip_limit;
  if (card.data.column !== to && typeof limit === "number") {
    const held = (await clax.db.query("cards", { column: to })).filter((d) => !d.data.archived);
    if (held.length >= limit) {
      throw clax.error("wip_limit", `${to} holds ${held.length} cards; its limit is ${limit}`);
    }
    // The limit spans documents, and a batch guards only what it writes.
    // Every move into a limited column also writes the column, pinned, so
    // two such moves at once cannot both land.
    writes.push({
      op: "update",
      collection: "columns",
      id: to,
      data: { revision: (column.data.revision ?? 0) + 1 },
      if_version: column.version,
    });
  }
  // The call's one write: a batch, pinned to the versions read. A conflict
  // (another run moved the card, or moved a card into the column, first)
  // ends the call with that code, which move declares; the library never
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

### `packs/board/skills/wip-limits.json`

```json
{
  "description": "How to move cards without breaking a column's work-in-progress limit.",
  "about": ["board.move", "board.cards"],
  "text": { "file": "wip-limits.md" }
}
```

### `packs/board/skills/wip-limits.md`

```text
# Work-in-progress limits

A column with a `wip_limit` holds at most that many cards that are not
archived. Read the columns with `board.columns.list()` before moving
several cards into one column, and move cards out of a full column
before moving others in.

`board.move` throws `wip_limit` when the column is full. Do not retry
the same move: tell the person which column is full and what you left
where it was.
```

### `packs/board/agents/groomer.json`

```json
{
  "kind": "task",
  "allow": ["board.cards", "board.move", "board.columns.list"],
  "model": "quick",
  "limits": { "max_steps": 8 },
  "words": { "file": "groomer.txt" }
}
```

### `packs/board/agents/groomer.txt`

```text
You groom the board. Read the cards and the columns. Move each card
whose title starts with "Done:" to the column Done, within every
column's work-in-progress limit, and say in your summary what you moved
and what you could not move.
```

### `packs/board/cases/move-archived.json`

```json
{
  "test": "board.move",
  "documents": {
    "cards": { "c1": { "title": "Old", "column": "Done", "archived": true } },
    "columns": { "Doing": { "position": 1 }, "Done": { "position": 2 } }
  },
  "args": ["c1", "Doing"],
  "expect": { "error": "not_found", "documents": "unchanged" }
}
```

### `packs/board/cases/move-to-doing.json`

```json
{
  "test": "board.move",
  "documents": {
    "cards": {
      "c1": { "title": "Write the spec", "column": "Backlog" },
      "c2": { "title": "Review", "column": "Doing" }
    },
    "columns": {
      "Backlog": { "position": 0 },
      "Doing": { "position": 1, "wip_limit": 2 },
      "Done": { "position": 2 }
    }
  },
  "args": ["c1", "Doing"],
  "expect": {
    "result": { "id": "c1", "title": "Write the spec", "column": "Doing" },
    "documents": {
      "cards": {
        "c1": { "title": "Write the spec", "column": "Doing" },
        "c2": { "title": "Review", "column": "Doing" }
      },
      "columns": {
        "Backlog": { "position": 0 },
        "Doing": { "position": 1, "wip_limit": 2, "revision": 1 },
        "Done": { "position": 2 }
      }
    }
  }
}
```

### The variant `clax:agents/triage-mine` (a document of the clax, not a file of the pack)

```json
{
  "base": "board/groomer",
  "allow": ["board.cards", "board.move"],
  "model": "quick",
  "limits": { "max_steps": 4 },
  "words": "Only look at the Backlog column. Never move cards out of Done."
}
```

### The pack hash

The listing of section 10 for these files:

```text
510e3c889a13026241442be0f79306b5fa20d244635b6f082558687ef46c1e29  agents/groomer.json
008fba5f2360a7fb765c99fb56097714e6f1bcaac7d6fa7a1d31c1717631cd6b  agents/groomer.txt
75cadcbb90debe6d6d8e4c313e5758c0e3d8bb213b9e9a23a00c95c46e4c90e7  cases/move-archived.json
0ba94caf61228b847215d0398762d415eb8f6e701d1af80e4e76cf12285b9cb4  cases/move-to-doing.json
1ff597ac7b4f3852fe09887b89198bed6f38a341f2f1af56f7e1abb53bf8b44b  lib.js
127530d57fbcfabb317e5b7aa2ccc2e0bb45332b8a13fd212dcb94cc3c795529  pack.json
b61f02ab922064132b5a8fd9af116a8e8d82d87f469701d7e2206af2b3d0cb63  skills/wip-limits.json
e463a6d738cdc27762a7e565ca1b0da2b5923ee3b85f2b3155286e029abd3764  skills/wip-limits.md
f43f9339d589a18160862ef7665fd443da9cc19083a84c091eae2f8f16ae4590  surface.d.ts
```

and the pack hash, the SHA-256 of those bytes: `sha256:cf89c818baf895c740d247276018525cf23ffcdab0980aa8d245df974d017771`. The variant is not part of it.

### The example checked against the rules

- **Layout (1).** Three fixed root files, entries directly in `skills/`,
  `agents/`, `cases/`; the two text files are referenced (`wip-limits.md` by
  `wip-limits.json`, `groomer.txt` by `groomer.json`); no other file. Names
  `board`, `wip-limits`, `groomer`, `move-archived`, `move-to-doing` fit their
  grammars. Every file is ASCII with line feeds only.
- **`pack.json` (2, 3).** `clax_pack` is `1.0`, two parts. `data` is 1.
  `cards` and `columns` are one-segment collection patterns, each in `read`
  and in `write`. `page` names
  `selection`, an operation not tagged `@waits`. `ask` is tagged `@waits`, so
  it is the page's unlisted.
- **Surface.** One `declare const board`, every operation documented with
  one access tag, `@throws` codes in the grammar and none a core code;
  `Card`, `Column`, `Task`, `Followup` and `Outcome` are declared;
  `Instruction` appears only in the kind's request and message and in the
  result of the `@waits` operation `ask`; the kind's result `Outcome` is an
  interface; `task` has `@allow board.*`.
- **Answerers (8.1).** Library operations: `cards`, `move`, `columns.list`.
  Static exports: `cards`, `move` (declarations) and `columns.list` (clause,
  bound to the top-level `async function listColumns`). They are equal. No
  library operation's result holds `Content`.
- **Library calls against `needs` and the one-write rule (8.5, 8.6).**
  `cards` and `columns.list` only read (`db.list` of `cards`, of `columns`).
  `move` reads `cards` and `columns` (`get`, `query`), then makes its one
  write: a `db.batch` of an `update` of `cards/<id>` and, when the target
  column has a limit, an `update` of `columns/<to>`, each pinned to the
  version it read. `cards` and `columns` are in `write`. Two moves into one
  limited column both write that column, so the second answers `conflict`
  and the limit holds. No library calls `set`, `update` or `delete`.
- **Skill (4).** `board.move` and `board.cards` each match an operation.
  Text by file, under 16 KiB.
- **Agent (5).** `task` is a kind; each `allow` pattern names an operation;
  `quick` fits the tier grammar; `max_steps` is 8.
- **`move-archived` (7).** `board.move` is a library operation; `["c1",
  "Doing"]` fits `(id: string, to: string)`. The library reads `cards/c1`,
  finds it archived and throws `clax.error("not_found", …)`; `move` declares
  `not_found`, so the outcome is `not_found`. No batch was sent, so the store
  equals the seed: `"unchanged"` holds.
- **`move-to-doing` (7).** `cards/c1` exists at version 1 and is not
  archived; `columns/Doing` exists with `wip_limit` 2; `c1` is in `Backlog`,
  so the limit is checked: `db.query("cards", {column: "Doing"})` answers
  `c2` alone, 1 is below 2; the batch updates `cards/c1` with
  `{column: "Doing"}` and `columns/Doing` with `{revision: 1}`, each with
  `if_version: 1`, the version read. The result
  `{"id": "c1", "title": "Write the spec", "column": "Doing"}` is a `Card`
  (three required strings, no other field) and equals `expect.result`. The
  store after differs from the seed only in `cards/c1`'s `column` and
  `columns/Doing`'s `revision`, which is `expect.documents`.
- **The variant (6).** At write: an object with `base` of the form
  `<pack>/<agent>`, known members only, two parsing patterns, 62 bytes of
  words. At start: `board/groomer` exists; *B* is `board.cards`, `board.move`
  and `board.columns.list` (the agent's `allow`, all inside the kind's
  `board.*`); `board.cards` and `board.move` each match an operation of *B*;
  `quick` is not above `quick`; `max_steps` 4 is not above 8. The run holds
  `board.cards` and `board.move`, on `quick`, for at most 4 steps.

---

## 13. Run state and long-lived state

What the scripts of a run may keep, from one script to the next and from one
run to the next. None of it is a file of a pack. It is here because a pack's
author needs it to know what a run of the pack's agent can remember, and
because a pack's library has none of it (13.9).

The names `state` and `kept`, and the start option `kept`, are the
owner's (the design's section 9, "Settled"). *Run state* is defined by the
browser design
(`docs/superpowers/specs/2026-11-19-claxbot-browser-design.md`, section 17, on
the branch of pull request 144, not merged); this text relies on it and
changes none of it. Run state is not built here: what this section says of
`state` is that design's. Long-lived state (`kept`) is built.

### 13.1 The levels

| Level | Lives for | Written by | Written how |
|---|---|---|---|
| A script's own variables | One script | That script | Ordinary JavaScript |
| Run state: the global `state` | One run, from script to script | The run | Plain assignment, written out when a script ends and committed with its step |
| Long-lived state: the global `kept` | From run to run, until deleted | Any number of runs at once | Transactions over its parts (13.5) |
| Documents | Until deleted | Any number of runs, and the page | Pinned batches, through a pack's library (8.6) |

A run always has run state. It has long-lived state only when it was started
on one (13.2). Both hold the same kinds of value (13.3).

### 13.2 Naming a long-lived state

A long-lived state belongs to one clax and has a name: one or more segments
joined by `/`, each a segment of the store's own grammar
(`clax_core::db::segment_ok`, `crates/clax-core/src/db.rs`: 1 to 200
bytes of ASCII letters, digits and `_ - . ~ : @ +`, not `.` or `..`), the
whole name within the store's path limits (`MAX_PATH_BYTES`, `db.rs`, and
16 segments, `MAX_SEGMENTS`, `db.rs`):
`triage`, `triage/c1`. A name that breaks this is refused (`invalid_name`).

- **A run is started on at most one,** named by the start's `kept`
  member, a string: a send of threads (`POST /api/bot/runs` `{…, kept:
  "triage/c1"}`), the start of a run of a pack's agent (`POST
  /api/artifacts/<id>/agent-runs`, the MCP tool `agent_start`). An agent
  file and a variant do not name one: whoever starts the run does. A page
  names none: `bot.start` (8.12) refuses `kept`, `kept_not_for_pages`.
- **It needs no creating.** A name nothing was committed to reads as a state
  with no parts.
- **Without it,** the run's scripts have no global `kept`.
- **Starting on a state takes a grant** (13.8). A start without one is
  refused `forbidden`.
- **Listing and deleting take the same right, asked of a person.** Whoever
  may start a run on a state, asked as a send's sender with no agent
  grant, may list and delete; an agent is refused both (`not_for_agents`),
  though an agent may start a run on a state. A clax's states are listed
  by name, each part with its version and size, never its value
  (`GET /api/artifacts/<id>/kept`), and a state is deleted whole
  (`DELETE /api/artifacts/<id>/kept/<name>`). A delete does not wait for
  or refuse the runs on the state, which the store could not do in one
  transaction with the parts: their next `kept.read` finds the parts
  absent, a commit pinned to a version they read meets `conflict`, and a
  script already begun keeps its snapshot.
- **The model is told.** A run started on a state reads, after the rest of
  its system prompt, the declaration of `kept` and these rules; a run
  without one reads nothing of them.

### 13.3 What either level may hold

What run state keeps: JSON values (`null`, booleans, finite numbers, strings,
arrays, plain objects) and Clax's handles, such as a browser `Page`, each
kept as a reference to a handle entry and restored as a working object.
Nothing else: no function, symbol, `bigint`, cycle, `Date`, `Map`, `Set`,
class instance or error, no member named `$clax`, nothing nested deeper than
64 levels.

| | Run state | Long-lived state |
|---|---|---|
| Size | 64 KiB encoded (the browser design's) | For each part, at most `clax_store::app_data::kept::MAX_KEPT_PART_BYTES` of JSON, and a value nested no deeper than `clax_bot_sandbox::MAX_KEPT_DEPTH`. A state has no count of parts of its own: each part counts as one document against the clax's document quota (`MAX_DOCS`, 5,000 an artifact, a constant of `crates/clax-store/src/docs.rs`). Its parts together hold at most what one whole read of the store returns (`MAX_UNLIMITED_QUERY_BYTES`, 32 MiB, `docs.rs`), so a committed state can always be read whole: a commit past it is refused `resource_exhausted`. A script is handed the whole state as text: a state whose snapshot is at least the script's memory limit (`Limits::memory_bytes`, 64 MiB by default) ends its run `failed` with `kept_too_large`, naming its size, before the script runs; one somewhat under it may still end the script at that limit |
| A value that cannot be kept | Left out, and listed in the script's result with its path and why | The transaction is refused `invalid`, naming the path and why; nothing is written |

Neither drops a value silently.

### 13.4 Parts, and reading them

A long-lived state's *parts* are its top-level members. Each part has a
version of its own, a whole number taken from the clax's one sequence of
versions (as a document's is): above every version the clax issued before,
and new at every commit of the part. A part's name is one segment of the
store's grammar (13.2), and neither `update`, which is the method's, nor
`then`, which would make `kept` a thenable. A change anywhere inside a part
is a change to the part.

- **A script reads a snapshot.** Before a script runs, `kept` is set to an
  object holding every part as it was last committed. It does not change
  while the script runs, whatever other runs commit and whatever this script
  commits: what `kept.update` answers is the way to see a new value.
- **It cannot be assigned to.** `kept` and its parts are frozen: assigning
  to `kept`, to a part, or inside one throws a `TypeError`, as does
  `delete`. Long-lived state is written only by `kept.update` (13.5).
- **A step keeps the snapshot it began with,** so a step executed again (a
  crash, a park, a failed commit) begins with the same `kept` and makes the
  calls it made, once the run is found still allowed to read it (13.8).
  The store keeps one version of each part, so the step
  keeps the parts it began with, their values with it, until it is
  committed; its commit keeps their names and versions alone, with those
  its calls read and committed.

### 13.5 `kept.update`: a transaction over parts

```ts
/** Replaces one part with what `fn` returns for its committed value. */
update<T>(part: string, fn: (value: unknown) => T): Promise<T>;
/** Replaces several parts, all or none. `fn` returns one value for each, in order. */
update<T extends unknown[]>(parts: string[], fn: (values: unknown[]) => T): Promise<T>;
```

```js
await kept.update("seen", (seen) => [...(seen ?? []), card.id]);

const [queue, claims] = await kept.update(["queue", "claims"], ([queue, claims]) => {
  const [next, ...rest] = queue ?? [];
  return [rest, { ...(claims ?? {}), [next]: me }];
});
```

- **The parts.** One name, or an array of names, each once, as many as one
  batch of the store takes (50 writes,
  `clax_store::app_data::check_batch`): a transaction is one batch. A part
  that does not exist has the value `undefined`.
- **The function.** `fn` is called with the committed value of the one part,
  or with an array of the committed values in the order named. It returns
  the new value, or an array of as many new values. Returning `undefined`
  for a part deletes the part.
- **`fn` is synchronous.** A function that returns a promise or any
  thenable rejects the update with a `TypeError` and writes nothing. So `fn`
  cannot make a call or wait on anything, and it is safe to call again.
- **All or nothing.** Every part named is replaced together, or none is.
- **A conflict is retried.** If another run committed one of the parts
  between the read and the commit, `fn` is called again with the fresh
  values. `fn` may therefore be called several times and must depend only on
  the values it is given. There is no count of tries of its own: each try is
  two host calls (below), and a script already has a limit on its calls. An
  update whose next try the script's remaining calls cannot cover rejects
  with the host error `conflict` instead of making it.
- **It commits at the call.** A committed update stands whatever the script
  does next: it is not undone when the script throws, is stopped, or its
  step is not committed.
- **The answer** is what was committed: the one new value, or the array.
- **If `fn` throws,** the update rejects with what it threw and writes
  nothing.

How it is carried out, which fixes its replay:

1. The prelude makes the host call `kept.read(parts)`, answered with each
   part's value and version.
2. It calls `fn`, and encodes what `fn` returned as run state is encoded
   (13.3). A value that cannot be kept rejects the update with `invalid`.
3. It makes the host call `kept.commit(parts, versions, values)`. The host
   writes the parts in one batch of the store, each pinned to the version
   read, under the call's operation ID: all land or none do, and the same
   call made again answers what it answered and writes nothing.
4. On `conflict`, back to 1.

Each host call is journaled at its own place, as every call of a script is,
and counts against the script's call limit: an update that succeeds at once
is two calls. A step executed again is answered from the journal, in the
same order, so `fn` is called as many times as it was and nothing is written
twice. `kept.read` answers only once its answer is journaled: a read whose
row cannot be written rejects the update with `internal`, and the step
executed again reads again.

Before any host call, `kept.update` rejects with a `TypeError`, and
writes nothing, for a first argument that is neither a name nor an array
of names, no name, a name that is not a string or breaks 13.4, a name
given twice, a second argument that is not a function, and an `fn` that
returns a thenable, or for several parts something other than an array
of as many values as parts. A call made once the script has finished
rejects `script_finished`.

Refusals of a host call, each a host error the update rejects with:
`invalid_args` (more parts than a batch takes, or a commit's lists not of
one length), `invalid` (a value that
cannot be kept, or a part over its size), `conflict` (the script's calls
cannot cover another try), `forbidden` (the run may no longer use the state,
13.8), `resource_exhausted` (the state's parts together would pass what a
whole read returns, 13.3), and the store's own refusal when the clax's
document quota is full (`quota_exceeded`). The new values of one
transaction together are also bounded by one host call's arguments
(`Limits::max_call_args_bytes`, 256 KiB by default): past it the update
rejects `invalid`.

### 13.6 Runs at once

Any number of runs may be on one long-lived state at once. There is no lock
and no queue.

- Runs that update different parts never meet.
- Runs that update the same part take turns, in the order their commits
  land. Each transaction sees the values the one before it committed.
- **A transaction is isolated only over the parts it names.** Inside `fn`,
  a read of `kept` is the script's snapshot (13.4), which may be older. A
  result that depends on a part must name that part.

So runs can coordinate through a shared state: of two runs taking the first
item of a queue in one update, each gets a different item.

### 13.7 Capabilities, and what people are shown

- **Either level may hold a handle,** and holding one gives nothing. A handle
  carries its own conditions, checked at every call. A browser page's root
  capability holds for the run that opened it only, so another run that
  finds it in a long-lived state is refused when it uses it, and a page
  whose session has ended answers that it has. Authority passes between runs
  by a grant, never by being stored.
- **Shown redacted.** People who may read a run see its run state and the
  long-lived parts its steps read and committed, each handle as
  `"<browser page>"` or `"<browser locator>"`. The handle entries never
  leave the store. Whether they see the parts' values, or only their names
  and versions, is not decided: a step keeps the names and versions alone,
  since a reader of the run need not hold the right to the state (13.8).
  The values `kept.read` answered stay in the run's call journal until the
  journal is pruned, so a step executed again is answered them; no reader
  route, export, event or audit record shows them.
- **Not documents.** Neither level is in the clax's document collections,
  and the page's `db` does not reach either. To show something in the page,
  a pack's library writes a document.

### 13.8 Authority

- **A run starts with no long-lived state.** Being started on one, and
  using it, takes `clax-db` `write` at level `admin` or above on the clax
  for the person the run acts for, under the agent grant that started it
  when an agent did (`clax_store::Store::check_kept_in`; on a hosted Clax
  also the run's document level there, `clax_server::bot::kept_allowed`).
  The owner's own run passes. The right covers every state of the clax: a
  state is not granted by name. Whether a right of its own replaces this
  is open (14.2).
- **A child run** may be started on a state only if its parent could be.
- **Checked at every call,** and when a script step's snapshot is read. A
  revoked grant makes the next `kept.read` or `kept.commit` answer
  `forbidden`, a commit's checked again in the transaction just before its
  write; once the write has landed its answer is the call's, whatever is
  revoked after. A snapshot that may no longer be read ends the run
  `failed` with the reason `forbidden` before its script runs, the
  snapshot kept with a step executed again (13.4) as much as a first
  read: a commit of that step that landed before the revoke is not
  answered again, since its script does not run. What was committed
  before stands.
- **A run records the state it was started on,** beside its artifact, its
  version and each pack's hash (9.3).

### 13.9 What a pack's library has

Neither level. A library has no global `state` and no global `kept`, in
a run's library service and in the page (8.11). What it keeps between
calls (in a service, its module's bindings; in the page, the page's
globals) lives only as long as the service or the page does: a cache,
never the record (8.9). A library that must remember something
writes a document.

A library test (section 7) therefore involves no state.

---

## 14. Open in this version

### 14.1 Decided here, where the design is silent

Each item is the choice this document made, then the alternative.

1. **Export names.** An operation is exported under its name below the
   surface; a nested one through a string export name
   (`export { listColumns as "columns.list" }`). Alternative: the last name
   only (collides across namespaces), or names joined with `__` (collides
   with identifiers holding `__`).
2. **Export forms.** Only `export async function` declarations and local
   export clauses bound to top-level async function declarations.
   Alternative: also `export const f = async () => …`.
3. **The transform** (8.4). The pack's `clax` bound on line 1, export
   syntax replaced by spaces, a default export mapping each operation's
   name to its function at the end; the service parses a call's arguments
   with `JSON.parse` in its own JavaScript. Alternative: the arguments as
   a JSON literal in the code, which turns a `"__proto__"` key into a
   prototype.
4. **`clax.error`** returns a host error, known by identity: the library
   service's own (`service.js`), which a model's script's `clax` does not
   have, and the code of an uncaught host error carried out of the sandbox
   (`ScriptError::code`).
   Alternative: a plain `Error` subclass read by `name`, which a script could
   forge.
5. **`conflict` and `forbidden` pass through** whatever the operation
   declares; other undeclared and core codes settle `invalid_result`, as
   `judge` does. Alternative: require every library `@write` operation to
   declare `@throws conflict`.
6. **Every other library failure** settles `provider_error`, reusing
   `surface.rs` and widening its documented meaning. Alternative: a new
   core code `library_error`.
7. **A second batch** rejects with the new code `one_write`, catchable, and
   any write attempt counts, failed or not. Alternative: end the library at
   once, uncatchable.
8. **Pinning in a batch.** Entries on documents the call read and found pin
   the version of the last read, else `invalid`; a `set` of a document not
   read, or read as absent, carries no pin and creates the document
   (`conflict` when it exists when the batch lands); an `update` or `delete`
   of a document not read keeps the pin it carries.
9. **`data`** defaults to `0`; a write refused for it is `forbidden` with the
   reason `pack_data_changed`, not a code of its own, because `forbidden` is
   what `db.batch` declares.
10. **Writing does not include reading.** Alternative: `write` implies
    `read`.
11. **Private documents.** A pattern written as `data/users/…` is refused; at
    call time no pattern covers `data/users/…` or a `{self}` prefix.
12. **`page` listing a `@waits` operation** is refused, under rule 7.
13. **`lib.js`** exists exactly when the library answers an operation.
14. **Strict files.** Unreferenced files, dotfiles and files outside the
    layout are refused; every file is UTF-8 with line feeds, no byte-order
    mark, no hidden characters; paths ASCII. Alternative: ignore dotfiles and
    normalise line endings before hashing.
15. **File references** are relative to the referencing entry's directory,
    with no `..`, ending in `.md` or `.txt`.
16. **A skill's `text`** may be inline as well as by file.
17. **Agent fields.** `allow` is required and may be empty; `model` defaults
    to `"default"`; `limits` are `max_steps`, `max_run_credits`,
    `max_run_minutes`; beyond the environment's, `invalid_settings` at start.
    Alternative: clamp to the environment's.
18. **Name grammars** for skills, agents, cases and variants: lowercase
    words joined by `-`.
19. **Variants.** The collection `clax:agents` alone is reserved, not every
    `clax:` name; collections below it are refused; `words` is optional; the
    tier order is `quick` < `default` < `complex`; a base limit left out
    leaves the variant bounded only by the environment; a missing base, and
    a variant gone or unreadable to its starter, is `unknown_agent`, a
    widening `agent_widens`, beside the design's
    `agent_stale`. Write refusals reuse the store's invalid-argument error
    with the code at the start of its message.
20. **Cases.** One call per file; `args` defaults to `[]`, `documents` to
    `{}`; exactly one of `result` and `error`; `expect.documents` is the whole
    store, versions not compared; a missing return is `null`; a test runs as
    the scratch store's owner with no db rules, clock `0`, seed `0`.
21. **Library clock and seed.** The step's `now_ms`; the seed from the
    SHA-256 of the outer call's journal key.
22. **The hash** is SHA-256 over a `shasum`-format listing sorted by path
    bytes, cases included, with no header line but one line for each pack
    it depends on (section 10, item 29).
23. **A library operation's result may not hold `Content` or `Image`.**
24. **Directories under `packs/` not listed in `clax.json`** are refused.
25. **The validator** reports every refusal up to `Settings::refusals`,
    one per file.
26. **Default bounds** (1.5): `Settings::default()`. Each is borrowed from
    the existing limit that governs the same quantity, and the files with no
    member of their own are held to a version's file limit, except the
    counts of skills and agents (`clax_pack::SKILLS`, `clax_pack::AGENTS`),
    which have no rule behind their figure yet.
27. **A batch guards only what it writes** (8.6). A rule that spans documents
    is kept by writing a shared document, pinned, in the same batch.
    Alternative: a batch entry that pins a document without writing it, and a
    version on a collection that a query could pin; the store has neither.
28. **Dependencies are calls, not imports** (8.10): declared per operation,
    acyclic, each answered by the other pack's library in the clax's one
    library service with its own `clax` and `needs`, and a writing call is
    the caller's one write. Alternative: a library imports another pack's
    library, which makes the caller's reach the union of both packs'.
29. **A pack's hash covers its dependencies' hashes** (section 10), so a
    change to a pack changes its dependents' hashes, and their test results
    are kept under the new hashes. Alternative: a dependent's hash covers
    only its own files.
30. **The page reaches a library through `claude.pack(name)`** (8.11), which
    loads the file and supplies its `clax`. Alternative: the page imports
    `lib.js` itself and Clax supplies a global `clax`.
31. **In the page, `needs` and the one-write rule are checks, not walls**
    (8.11), since the page's own `db` reaches the same collections.
32. **A long-lived state's parts are its top-level members** (13.4), each
    with a version. Alternative: any path into the state is a part.
33. **`kept` is a frozen snapshot, written only by `kept.update`** (13.4,
    13.5), and an update does not change the snapshot. Alternative: plain
    assignment committed with the step, as run state is, which loses one of
    two runs' writes.
34. **A value that cannot be kept refuses the transaction** (13.3), where
    run state leaves it out and lists it. A transaction is all or nothing, so
    it does not commit part of what `fn` returned.
35. **Most limits are borrowed** (13.2 to 13.5): the parts of one
    transaction are the store's batch limit; the parts of a state count
    against the clax's document quota and together hold at most what one
    whole read returns; the tries of an update are bounded by the script's
    call limit; names follow the store's segment grammar and path limit.
    Two are this section's own, with no existing limit behind them: a
    part's size (`MAX_KEPT_PART_BYTES`, written as run state's, which is
    not built) and a value's depth (`MAX_KEPT_DEPTH`). Alternative: limits
    borrowed from existing ones for those two as well.
36. **An update is two journaled host calls a try** (13.5), so that a
    replay calls `fn` as often as the first run did. Alternative: one host
    call that carries the function's source, which the host cannot run.
37. **A pack that reaches documents needs the `db` capability** (2.1,
    C16), checked against `clax.json` with the pack, since the clax's site
    refuses every document call without it. Alternative: accept the pack and
    let each library call answer `forbidden`.
38. **The module's early errors of strict code** that a parser leaves to
    later analysis (`with`, `delete` of a name, legacy octals, a function
    an export is bound to declared twice) are refused by the validator
    (8.3); the rest of a module's early errors are the engine's, at each
    call. Alternative: a full semantic analysis in the validator.
39. **`lib.js` is parsed on a stack sized from its bytes** (8.3), on a
    thread of its own, as a ClaxBot script is: no text is refused for how
    deep it nests, and one the system cannot reserve the stack for is
    refused `too_large`. Alternative: a bound on nesting checked by a scan
    before the parser, which would have to read JavaScript as the parser
    does and refuses texts the parser takes. On wasm32, which has no
    threads, the parse runs where it is.
40. **HTML-like comments are refused in `lib.js`** (8.3), since a module
    and a script read them differently (decided when a library ran as a
    script; both places now load it as a module). Alternative: refuse only
    those the module and the script read differently.
41. **A top-level binding named `clax` is refused** (8.3), beside `JSON`,
    since the page passes `clax` to the function it makes of S′ (8.11)
    and a library is given it. Alternative: let a library shadow `clax`,
    and call the library's copy, not Clax's.
42. **A JSON file of a pack nests at most 128 deep** (1.5), what
    `serde_json` reads by default. Alternative: 32, the depth of a stored
    document.
43. **The count a report gives beyond its refusals is of files** (11), the
    files with a refusal it leaves out, one refusal at most for each.
    Alternative: the count of refusals left out, which one refusal a file
    makes the same number.
44. **A reference to an empty file is refused `invalid_field`** at F9 or
    G10 (11), since a skill's text and an agent's words are not empty.
    Alternative: `missing_reference`.
45. **`clax.json` is read as a publish reads it**, and more strictly: a key
    given twice is refused (A1). Alternative: read only `bot.packs`, which
    passes a file a publish refuses.
46. **U+2028 and U+2029 are refused in every file of a pack** (1.2).
    Alternative: refuse them in `lib.js` only.
47. **A pack is refused for a refused pack it depends on** (C17), with a
    refusal of its own naming that pack. Alternative: withhold its hash
    and say nothing of it.
48. **A skill's, an agent's or a case's name is at most 59 bytes** (1.3),
    so that its file is one segment of 1.2. Alternative: let a segment be
    69 bytes for an entry's file.
49. **A path that is not a regular file is refused inside the check**
    (1.2, B1), so its pack has no hash, and a directory holding no file is
    not part of a clax's packs (1.1). Alternative: refuse an empty
    directory.
50. **An eval's bounds borrow an agent's** (7.7): `trials`, `pass`, a
    count and `steps.max` are whole numbers up to 4,294,967,295, as an
    agent's limits are (5.1), with no setting of their own. Alternative: an
    environment setting for the trials of a case (left to the owner).
51. **An eval needs `expect`,** as a library test does, though each of its
    members is optional. Alternative: an eval with no assertion, which
    passes whenever its run is not inconclusive.
52. **A page answer's `args` are checked and given back as a call's**
    (`Operation::check_args`), so a call's arguments match them by exact
    equality whether or not an optional one was written. Alternative:
    compare as written.
53. **`clax.skills.read` is a core surface's** (4.4): `skills`, bound into
    every run of Clax's own kind and into a pack agent's run told of at
    least one skill, beside `clax`, counting toward
    no limit on joined surfaces; `skills` is a reserved name (1.3).
    Alternative: a namespace of Clax's own surface, which a run of a
    pack's agent, holding nothing of Clax's own, could not reach.
54. **A run's listing is kept in its `skills` binding** (4.3), its scope
    `{"skills": [{"name", "pack", "hash", "description"}]}` (`name`
    qualified, `<pack>/<skill>`), packs in name
    order and each pack's skills in name order, so it is the same on every
    turn and after a restart. Alternative: work it out again each turn
    from the patterns and the bound operations.
55. **A skill is named `<pack>/<skill>`** (4.4), as an agent is named,
    so two packs' skills never collide; a bare name is `not_found`, naming
    the qualified one. Alternative: a bare name, with a name two bound
    packs both list listed for neither.
56. **A skill read passes the gate of a library call** (9.1): the run's
    person still reaches the clax, or the read is `forbidden`, journaled as
    the call's outcome. Alternative: a skill read answered whoever the
    person now is to the clax, the text being only data.
57. **No limit of its own on a run's listing.** It is bounded by the
    packs in a clax, the skills in a pack and a description's bytes (1.5):
    7 × 32 lines of at most 256 bytes. Alternative (left to the owner): an
    environment limit on the listing's bytes, with a line saying how many
    skills were left out.

### 14.2 Left open by the design

The design settles these, and this text follows it: one write a call is
enforced (8.6); a raised `data` stops the writes of runs on older hashes
(9.4); a variant's words are data in every run (6.6); a pack is part of the
clax's source and needs no approval, a new run binding the current
version's pack once its cases pass on this build (9.1); the page may call a pack's library, and a pack may call other packs
of its clax (8.10, 8.11); a version is published only when its packs pass
(9.2); a run has run state and may be started on a long-lived state, which
is written by transactions over its parts (section 13).

Still open:

- **The grant** that lets a run be started on a long-lived state (13.8):
  built as `clax-db` `write` at level `admin` on the clax, covering every
  state of it, until the owner chooses between that and a right of its
  own (`clax-kept`).
- **Who deletes a long-lived state,** and when one nothing has read for a
  long time may be removed.
- **Run state is not merged.** Section 13 relies on pull request 144's
  `state`; if that changes before it lands, 13.3 and 13.7 change with it.

- **The tests' build key** names Clax's version, the library runtime's
  revision and the engine, not the build itself: dev builds of one version
  share their results (9.2).
- **Whether cases are inside the pack's hash.** This text keeps them
  inside, so editing a test changes the hash and runs the tests again; the
  alternative gives cases a hash of their own that keys results only. The
  file texts the store records for binding leave `cases/` out (9.1).
- **Depth and breadth limits** for runs that start runs, and the child-run
  operation itself, which does not exist (`clax.d.ts` has no `runs`
  namespace).

### 14.3 Where this text and the design were made to agree

- The manifest's version is `major.minor`; patch numbers are the text's.
- A skill's `about` names operations or allow patterns of the pack; the
  design's example is `["board.move", "board.cards"]`, which this text's
  example uses. An exact pattern still names an operation, never a namespace
  (`allow.rs`), so `board.columns` alone would match nothing here.
- The surface of the design's section 3 declares `Card`, `Column` and
  `Followup`; this text's example declares the same three.
- Rule 1 reads "data: typed values and the plain text they name", which
  covers the `.md` and `.txt` files skills and agents reference.
- An eval's fixture is reserved as `fixture`, so a case's `documents` has one
  shape: an inline store.
- A pack needs no approval and has no states (9.1): a new run binds the
  pack of the clax's current version, and a run keeps the hash it started
  with until it ends.
- **Who wrote a variant.** The design says Clax keeps no record of who
  wrote a variant; 6.6 keeps the version's recorded authors with the
  run's copy of it (`PinnedVariant::authors`), as the code does.
- **Evals (1.1).** The design's example names its fixture as a string,
  `"fixtures/backlog.json"`; 7.7 writes a file as everywhere else in a
  pack, `{"file": …}`, or the store inline, and 1.2 gives a 1.1 pack the
  directory `cases/fixtures/` for its fixtures' `.json` files. The
  example's `"result": {"moved": {"min": 1}}`, read as 7.3 reads `result`,
  would demand an object holding `min`: an eval's `result` is a matcher,
  with `equals` for a literal. Its case is named `groom-backlog`, which is
  what the groomer of 12 does to it.

### 14.4 Where the design or its findings disagree with the code

- **`conflict` is not a core code.** The review behind the one-write rule
  says a library needs no `@throws conflict` because `conflict` is a core
  code; `CORE_CODES` (`crates/clax-surface/src/wire.rs`) does not hold
  it. This text makes `conflict` pass through by its own rule (14.1, item 5).

