# Using and developing Clax

Clax is a local server for HTML artifacts that agents publish. It stores every version of each artifact and serves a gallery and viewer in your browser, where people comment on a page and send comments back to the agent that published it.

Comments and agents' replies are Markdown, with GitHub's tables, strikethrough, task lists and bare links, and shown rendered in the browser, in the thread and in an approval card alike; so is the text of an agent's question (its previews stay verbatim in monospace). Images show as links and HTML as text, and a link opens only to an `http:`, `https:` or `mailto:` address (`docs/contract.md`, "Comments and feedback").

## Prerequisites

Rust 1.94 (pinned by `rust-toolchain.toml`), Node 22, and `just`. The tests
also need git 2.44 or later on `PATH`: the git capture tests build fixture
repositories with it, and Clax captures nothing under an older git.

## Install

Install the plugin for your harness; that is all. The plugin downloads the
Clax release it pins on first use (see "Which clax the plugins run" below).

- Claude Code: `/plugin marketplace add empathic/clax`, then
  `/plugin install clax@clax`.
- Codex: `codex plugin marketplace add empathic/clax`, then
  `codex plugin add clax@clax` (a clone works in place of
  `empathic/clax`).
- Grok Build, from a clone: `grok plugin install <clone>/plugins/clax-grok --trust`.
- Antigravity (the `agy` CLI), from a clone: `agy plugin install
  <clone>/plugins/clax-antigravity`.
- Pi, from a clone: `pi install <clone>/plugins/pi`.

In Claude Code the tools work in the same session once `/plugin install`
reports the plugin active; its `SessionStart` hook, which adds the daemon
URL and any waiting comments to the session's context, runs from the next
session on. In the other harnesses, start a new session afterwards.

In Claude Code's Manual mode, each Clax tool call asks first, `status`
included, until you allow the tools: the plugin does not approve them for
you, outside its own `/clax:` commands. Add
`"mcp__plugin_clax_clax__*"` (every Clax tool), or at least the read-only
ones, to `permissions.allow` in `~/.claude/settings.json` or a project's
`.claude/settings.json`; the Claude Code plugin's README ("Allowing the
tools") has the lines.

The first start of the plugin's MCP server
downloads the pinned release (about 10 MB) into `~/.clax/bin/<version>/`,
checks it against the checksum the plugin carries, and runs it; one download
serves every harness. Hooks never download, so a session's first hooks may
do nothing while the MCP server is still downloading.

### From a clone, with your own build

```
just install
```

It builds the web UI and `clax` (see Prerequisites), installs `clax` into
`$CARGO_HOME/bin` (`~/.cargo/bin` by default; `cargo install --locked --root
"$CARGO_HOME" --path crates/clax-cli`), and runs `clax init`. When your
agents' daemon (the one for `~/.clax`) runs that `clax`, `just install`
stops it with `clax stop`, so the next agent call starts it again from the
new build. Without that, a reinstall at the same version would leave the old
build running, since clients keep a daemon of their own version. A daemon of
any other executable, such as `just watch --shared`'s, is left running and
named. `clax init` writes the Clax plugins built into that binary to
`~/.clax/marketplace/`, registers them with each harness whose CLI is on
your `PATH` (Claude Code, Codex, Pi, Grok Build and Antigravity), and sets the `bin`
setting in `~/.clax/config.toml` to itself, so the plugins run your build
rather than the release they pin. The registration replaces any older one,
including registrations under Clax's previous name. When Pi's
`settings.json` already lists the Clax Pi package from npm
(`npm:@empathic/clax-pi`) or from git, `clax init` keeps that registration,
adds no copy of its own for Pi, and says how to switch (`pi remove
<source>`, then `clax init` again): Pi does not start with two copies. Start a new
session in each harness afterwards. Moving or deleting the clone afterwards changes
nothing.

For Codex, `clax init` also offers, once, to approve the Clax tools that
replace or remove data (`delete` and the `db_*` writes) or spend credits
(`agent_start`), which Codex
otherwise stops to ask about mid-task: it prints the lines for
`~/.codex/config.toml` and adds them when you say yes (`--yes` for
scripts). The other tools run without asking. `plugins/clax/README.md`
("Tool approval") has the details.

For Grok Build, `clax init` installs the clax-grok plugin (`grok plugin
install <dir> --trust`) whenever `grok` is on your `PATH`, including when
Grok is the only harness installed; `clax uninit` uninstalls it. Grok also
discovers the Claude Code plugin from `~/.claude`; enabled there, that copy
stands down and only clax-grok's tools (`clax_grok__publish` and the rest)
act. Grok asks before each MCP tool call; for headless runs, pass
`--always-approve` or `--allow 'MCPTool(clax_grok__*)'`.

For Antigravity, `clax init` installs the clax-antigravity plugin (`agy
plugin install <dir>`) whenever `agy` is on your `PATH`; `clax uninit`
uninstalls it. Antigravity asks before every MCP tool call, so `clax init`
offers to add the rule `mcp(clax-antigravity_clax/*)` to
`~/.gemini/antigravity-cli/settings.json` (`--yes` for scripts). `clax
uninit` leaves it in place. `plugins/clax-antigravity/README.md` has the details.

`just uninstall` reverses it: `clax uninit` removes the registrations (and
`~/.clax/marketplace/` once no harness refers to it) and the `bin` setting
when it names the installed `clax`, the agents' daemon is stopped when it
runs that `clax`, then `cargo uninstall clax-cli` removes `~/.cargo/bin/clax`.
It leaves `~/.local/bin/clax` alone, since that one comes from `install.sh`,
and never touches your data in `~/.clax`.

### The `clax` command on PATH, without a clone

```
curl -fsSL https://github.com/empathic/clax/releases/latest/download/install.sh | bash
```

`install.sh` puts the release's `clax` in `~/.local/bin` (or
`$CLAX_INSTALL_DIR`), after checking it against the release's `SHA256SUMS`.
The plugins do not need it. `clax init` then registers that binary's plugins
and points them at it, as `just install` does. GitHub serves release files
only while the repository is public; for a private repository both
`install.sh` and the plugins' download get a 404.

### Which clax the plugins run

Every plugin (Claude Code, Codex, Grok Build and Antigravity through
`scripts/ensure-clax.sh`, Pi through its copy of the same script) runs, in
order:

1. `CLAX_BIN`, when set: it must be a usable `clax`, or that is the error.
2. The `bin` setting in `~/.clax/config.toml` (`$CLAX_HOME/config.toml`),
   one line, `bin = "<absolute path>"`, before any table. `clax bin set
   <path>` (or `clax bin set --this`) writes it, `clax bin clear` removes it,
   and `clax bin` shows what the plugins run and why. `clax init` sets it;
   `clax uninit` clears it.
3. The release the plugin pins, installed in `~/.clax/bin/<version>/clax`
   with its sha256 in `clax.sha256` beside it. The wrapper checks that hash,
   then `--version`, before every run, and downloads the release again when
   either fails. After installing a release it removes older version
   directories but the newest of them, which a daemon started by the
   previous plugin may still be running from.

`PATH` is never consulted. A binary named by `CLAX_BIN` or the `bin` setting
whose version differs from the plugin's runs with a warning. When a plugin
half works, `clax doctor --agent <claude|codex|pi|grok|antigravity>` checks each layer;
its `binary` check shows which `clax` the plugins run and why. If the MCP
server cannot run `clax` at all, its one tool, `status`, says why, and
`~/.clax/logs/hooks.log` has the details.

## Use

```
clax publish index.html --dir site   # publish a directory; prints the artifact URL (--json gives the ID)
clax open <ID>                       # open an artifact in the browser, signing it in
clax login [path]                    # print a one-use sign-in link for a browser
clax logout                          # end every browser's owner session (each needs clax open again)
clax list                            # list artifacts (--tag <tag>, repeatable: only those carrying every tag)
clax tags                            # list the tags; the owner makes them: clax tags create|edit|delete
clax tag <ID> --add draft --remove x # add or remove an artifact's tags (existing tags only)
clax read <ID> --path style.css      # print a published file (--json gives the read tool's result)
clax asset upload <ID> photo.png     # upload assets; prints each asset URL
clax comments                        # open comment threads on every artifact, newest activity first (--all adds resolved)
clax comments <ID>                   # one artifact's threads
clax comments <ID>#2                 # show thread #2 in full (also: a thread ID)
clax comments reply <ID>#2 "Thanks"  # reply as you (- reads stdin); also resolve, reopen, send
clax comments name "Alex"            # your name, in the CLI and every browser of yours
clax versions <ID>                   # versions: label, publisher, time, threads addressed
clax db get <ID> tasks t1            # the page database: get, list, query, set, update, delete, str-replace, batch
clax queue create <name> --origin <ORIGIN> --write-env .env  # make a queue and its service grant; run by an agent, ask its person for one and wait
clax queue ls --queue <QID>          # a report queue's active reports (CLAX_QUEUE sets the queue; --state all for every state)
clax queue show <report>             # one report: context, conversation, fixes; also clip, diagnostics
clax queue claim <report> --session <SID>  # also renew, release, reply, fix --summary …, resolve --reason …
clax queue follow <QID> --session <SID>    # one JSON line per report filed into the queue or reopened
clax status                          # show whether the daemon is running, whether a browser is signed in and which agents are working on what
clax doctor                          # check the home directory, daemon, database, and stored files
clax doctor --fix                    # also remove stray temp files and stale rows (never live artifacts' rows)
clax doctor --agent codex            # also check each layer of a harness's plugin: claude, codex, pi, grok or antigravity
clax content                         # where this home keeps its artifacts' versions: in git, or still in files
clax content cleanup --dry-run       # list the old version files of artifacts moved into git (without --dry-run, remove them)
clax passkeys reset                  # with the daemon stopped: remove every confirmation passkey and stop requiring one
clax stop                            # stop the daemon
clax serve --bind 0.0.0.0            # serve connected people on the LAN (stop a running daemon first)
clax connect <invite URL>            # connect this machine to someone else's Clax as a person (--status, --off)
clax people                          # (the owner) list people, their rights, machines and agents, and the People link
clax agents                          # list your agents; clax agents rename <agent> <name> renames one
clax approvals                       # list whose content reaches your agents, and what waits for you
clax init                            # register the plugins with each harness (clax uninit removes them)
clax bin                             # show which clax the plugins run (clax bin set <path> | --this, clax bin clear)
clax bot surface check shell.d.ts    # check a ClaxBot surface file (.d.ts or a .json manifest); prints what a model would read
clax bot surface convert shell.d.ts  # write it in the other notation (--to dts|json, -o <file>)
clax pack check [DIR]               # check a clax's packs (clax.json and packs/) as a publish does; prints each valid pack's hash
clax pack test [DIR]                # run the packs' library tests (cases/) as a publish does; --case <name> runs one
clax pack eval <artifact> <pack>    # run a pack's evals (its agents, with a model) on the daemon: says what it spends, then each tier's passes
clax haiku                           # print one of ten haiku about Clax
```

The daemon starts automatically on first use. Data lives in `~/.clax`; set `CLAX_HOME` to use a different directory. The daemon listens on port 7480, or on the `[serve] port` that the home's configuration sets; `CLAX_PORT` overrides it, and `--port` overrides both. When another program already holds that port, the daemon takes the next free one of the following 20 and its URLs say so; only when all are held, or when you chose the port with `CLAX_PORT` or `--port`, does the plugins' MCP server stop and name a free port to set instead. Clax never stops what holds a port.

Pages that declare `sample` ask Claude with an Anthropic API key on your machine: the same key ClaxBot uses. To turn `sample` on, store a model key in Settings (yours, or the instance's) as you would for ClaxBot, or start the daemon with `ANTHROPIC_API_KEY` set; a key stored or removed in Settings counts from the next call, with no restart. When several are present, the one in `[sample] api_key_env`'s variable (`ANTHROPIC_API_KEY` unless the table names another) wins, sent to `[sample] base_url`; else the key ClaxBot's next run would take, in ClaxBot's order (your own key stored in Settings while in use, then `[bot] api_key_env`'s variable, then the instance key stored in Settings), sent to ClaxBot's base URL when its API is Anthropic's. The `[sample]` table in `config.toml` sets the rest:

```toml
[sample]
provider = "anthropic"               # or "stub", which echoes the prompt (tests and demos)
api_key_env = "ANTHROPIC_API_KEY"    # the environment variable that holds the key
daily_call_cap = 200                 # optional: at most this many calls per artifact a day
```

Only your own browser spends the key: the page asks you to allow it once each time it loads, and the top bar counts today's calls. A viewer on another machine never can. Without any of those keys, or with an invalid `[sample]` table, sample is off and pages hide the feature; `clax doctor` reports which on its `sample` line. In a checkout, `just demo-room-sample` publishes a room page and a sample page in a scratch daemon, with the stub provider unless `ANTHROPIC_API_KEY` is set.

A page that declares a capability reaching past itself (the internet, Claude, Clax's controls, notifications, sharing, files, the camera or your location) gets it only once the person who answers for the artifact approves it in Clax: on your own Clax, you as its owner; on a hosted Clax, the page's maker. Never an agent or the page. When a version declares something new, or a new `net` host, the artifact's view shows an approval bar to those who may approve: Review opens a dialog naming what the version asks for and what approving lets the page do, with Approve and Not now. Until it is approved the page's `use()` resolves `null` for it and the version before keeps what was approved. The Permissions panel (More › Permissions…) lists what the page declares and what is in force, with the network hosts, the Claude grant and the reads of other artifacts' documents, each with its revoke, and a Withdraw for an approved capability. Your approval also grants the network hosts and the Claude use that waited; a hosted maker's approval leaves those to your answer the first time the page uses them. The routes are in `docs/contract.md` ("Approving capabilities").

Every setting in `config.toml` can also come from the environment: `CLAX_<TABLE>__<KEY>`, a double underscore for each level (`CLAX_SERVE__PORT=7481`, `CLAX_SAMPLE__MAX_TOKENS=8000`, `CLAX_BOT__MODELS__DEFAULT=claude-opus-5-5`), which overrides the file, which overrides the defaults (`[hosted]` alone is read from the file only). An invalid table turns off only what it configures; `clax doctor` warns about it. The `[bot]` table configures ClaxBot (its provider, models, caps and credits; `docs/contract.md`, "`config.toml`"). The local daemon's `GET /api/settings` lists every setting with the value in effect and where it came from (`default`, `file` or `env:<NAME>`), and the value pending the next start when the file now differs, and `PUT /api/settings` writes the ones the file holds back into `config.toml`, keeping its comments; the owner and the admins the owner names may use either, and a change takes effect when the daemon next starts. ClaxBot runs in the daemon once a model key is set: `[bot] api_key_env` names the variable it reads the instance key from (`ANTHROPIC_API_KEY`), or an admin sets one in Settings, Model provider; its runs, credits and audit are in Settings (Your ClaxBot, the ClaxBot screens and the Audit log) (`docs/contract.md`, "ClaxBot routes"). ClaxBot speaks Anthropic's Messages API by default; `[bot] api = "openai"` (Chat Completions, as Mistral and Subconscious serve it, `base_url = "https://api.mistral.ai/v1"`) or `api = "gemini"` (`base_url = "https://generativelanguage.googleapis.com/v1beta"`) points it at another provider, as does the API picker under Provider. `[bot.models]` names a model for each of three tiers, `quick`, `default` and `complex`; a run takes its tier's model when it is made and keeps it, and every run is made on `default` today. A model a run uses is priced, unit by unit, by its rate card (its four token lines, each at cost plus margin or at fixed credits per million tokens), else by tokenulator.dev's price catalog for the provider in effect (which the daemon fetches once a day from `[bot] price_catalog_url`, tokenulator.dev's by default; `off` turns it off), else by the instance's default rates; a price no admin set is an estimate (with "Require an explicit price" set, a model without a rate card is refused instead). Settings, Pricing shows each model's credits per million tokens and where each rate comes from, flags a rate card whose cost drifted from the catalog's, and edits, adds (by hand or from tokenulator.dev) and removes rate cards, the default rates and the catalog's refresh; the model pickers under Provider show each listed model's price, and say when one is only estimated. A `[bot]` value set in the file or the environment overrides the admin pages' one and shows read-only there.

ClaxBot can search the web and read pages (`clax.web.search` and `clax.web.fetch`) once an admin turns either on in Settings, Web access. Fetching needs nothing more: the daemon fetches pages itself, as `Mozilla/5.0 AppleWebKit/537.36 (KHTML, like Gecko; compatible; ClaxBot/1.0)` (a hosted daemon adds `; +<its public origin>` before the closing parenthesis; a local one names no address of its own), resolving every name it fetches, on each redirect too, and connecting only to an address it checked is public, and converts HTML to Markdown itself, so the page goes nowhere else. Searching, and reading PDF and Office documents, need a Cloudflare account to send them through: the account ID and an API token with Workers AI Read and AI Gateway Read (check against your account), set on the same page (the token sealed like a model key, and sent only to `https://api.cloudflare.com`). Without both the page says search needs them, a search is not offered, and a PDF or Office document is refused; whatever the credentials, web use is off when the instance's public origin or site domain names no host, since the instance could not then refuse a fetch of its own hosts (the page shows the reason, `unavailable` in `GET /api/admin/web`, which also carries a Worker's finding that its AI binding cannot run where it runs); setting or clearing them takes effect at once, in runs already going too. Searches go through Cloudflare's Web Search API on the account's AI Gateway, billed to its AI Gateway credits or a provider key stored on the gateway (`byok_alias`); PDF and Office documents are converted to Markdown through Workers AI. The `[bot.web]` table sets the same settings the Web page shows, as the rest of `[bot]` does:

```toml
[bot.web]
max_searches_per_run = 10     # at least 1
max_fetches_per_run = 20      # at least 1

[bot.web.search]
enabled = false
provider = "ceramic"          # ceramic, exa or linkup
gateway = "default"           # the AI Gateway ID
byok_alias = ""               # a provider key stored on the gateway; empty for none
limit = 5                     # results per search, 1 to 10

[bot.web.fetch]
enabled = false
url_rule = "sourced"          # sourced, any_public or allowlist
allowlist = []                # hosts for allowlist; "*.example.com" matches subdomains
```

The per-run caps count every search and fetch that reached the source, whether or not it was charged: a failed search is free but counts, so a script cannot retry a provider that is down without end; a page read again from the run's page store neither costs nor counts. A failed web call throws a `HostError` whose `code` says why and whose `retryable` is true when the same call may succeed if made again.

The account ID and token are set only in Settings, Web access. For tests, `CLAX_TEST_WEB_FIXTURES=<path>` in the daemon's environment answers every search and fetch from that JSON file (`{searches: {<query>: [hit]}, pages: {<url>: {status, content_type, text, links} | {redirect}}}`) instead of Cloudflare, and web use counts as configured.

A host gives ClaxBot's runs operations of its own as a surface definition (`docs/superpowers/specs/2026-11-10-claxbot-surfaces-design.md`, "The surface file"), written as a `.d.ts` file, for a person, or as a JSON manifest, for a program; both say the same, and `crates/clax-surface`'s documentation gives each notation. `clax bot surface check <file>` reads one, by its name (`<name>.d.ts` or `<name>.json`), as a host's, and prints the declaration a model would read of it; `--dts` prints the definition as a `.d.ts` file again instead, as Clax writes one, and `--ops` its operations as a table (the name a script calls, access, whether it waits, whether it runs once, error codes), so an author sees what was understood. A file that is not a definition is refused on stderr with what is wrong and where, a mistake a line: `error: shell.d.ts:12: …` for a line of a file, `error: shell.json: /operations/2/params/0/schema/minimum: …` for a value of a manifest, by its JSON Pointer; the command exits with 1. A manifest's mistakes are said in its order, the first of each operation, interface and kind (a program gets every entry wrong the same way), 64 at the most, and a last line then says how many entries were not looked at; a `.d.ts` file's first is. A file that reads may get notes on stderr (`note: shell.json: …`, exit 0) for an allow pattern of a kind that matches no operation of the surface or of Clax's own: it will match only another surface's, or was written without the surface's name (`settings.*` for `shell.settings.*`); a pattern of one name with no `.` that names nothing (`windows` for `shell.windows`), and one whose first name is `clax` (Clax's operations are named without it), are refused. `--ops` lists what each kind allows after the operations. With `--json`, stdout has one object, `{"name", "notation", "operations", "kinds": [{"name", "allow"}], "notes", "text"}`, or for a file that is refused `{"file", "errors": [{"line" or "pointer", "message"}]}` and nothing on stderr; the last error has `"stopped": true` and `"unread"` when the reader stopped there. `clax bot surface convert <file>` writes the definition in the other notation (`--to dts` or `--to json` names one), on standard output or to `-o <file>`, which it replaces only with `--force` and never when it is the file being read (a file's `//` comments and layout are not part of its definition, and would be lost); it writes nothing for a file `check` refuses. What it writes is the same text for the same definition whichever notation it read. A printed `.d.ts` file names the core's types (`Int`, `Instruction`, `Content`, `Image`), which no file of Clax's declares yet: to type-check it with `tsc`, declare them beside it (`type Int = number; type Instruction = string;`, and the other two as your host is given them). `--own` reads the file as Clax's own surface (`crates/clax-bot/src/clax.d.ts`), which may be named `clax` and may charge. Both commands read the file and nothing else: no Clax home, no daemon, no network.

A clax carries its own agents as packs, `packs/<name>/` beside its `clax.json` (`docs/superpowers/specs/2026-11-30-claxbot-packs/pack-api.md`, the Pack API reference). `clax pack check [DIR]` reads the clax's directory (default: the current one, which holds `clax.json`): its `clax.json` and every file under `packs/`, nothing else, and makes every check of the reference's section 11, as a publish will. A refusal is a line on stderr, `error: <path>: <code>: <message>`, the path from the clax's directory, with `:<line>` after it for a line of the file or `#<JSON Pointer>` for a value of it (`error: packs/board/pack.json#/needs/db: missing_capability: …`), one at most for each file, 64 at the most; the command then exits with 1. Stdout has `<pack> sha256:<hash>` for each pack that passed every check (the hash runs and test results name it by, section 10), then `Pack API 1.1`, the versions this Clax speaks (for each major, the highest minor: 1.1 takes packs that name 1.0 and 1.1). A symbolic link or another file that is not a regular file under `packs/` is refused (`unexpected_file`) and not followed; a file that is not UTF-8 is refused `not_text`. With `--json`, stdout has one object, `{"ok", "pack_api", "packs": [{"name", "hash"}], "refusals": [{"code", "step", "file", "line" or "pointer", "message"}], "unread"}`, and nothing on stderr. It reads no Clax home, starts no daemon and uses no network. `crates/clax-pack/fixtures/board` is the reference's example as files.

`clax pack test [DIR] [--case <name>]… [--json]` runs the library tests of a clax's packs (the reference's section 7), as a publish will. It reads and checks the directory as `clax pack check` does, and a clax that check refuses is reported as `check` reports it, with exit status 1. Then each case of each pack runs: one call of its library operation on a scratch store in memory seeded from the case, as its owner, in the sandbox the daemon runs scripts in, the clock at 0 and `Math.random` seeded with 0. Stdout has one line a case: `ok board/move-archived`, `FAIL board/move-to-doing: expected result {…}, got error forbidden: …` (or that the documents differ), `INCONCLUSIVE <pack>/<case>: <why>` for a case that ran out of CPU or memory twice; under a failing case the documents' difference, one indented line a document (`missing <collection>/<id>`, `unexpected <collection>/<id>`, `differs <collection>/<id>: expected …, got …`); under any case its `console.log` lines, indented and prefixed `log: `; after a pack's cases, `skip <pack>/<case> is an eval, which runs a model: …` for each eval (Pack API 1.1, section 7.7), which this command never runs; `<pack>: no cases` for a pack with none; and last `<n> passed, <n> failed, <n> inconclusive`. Values and messages are cut short and escaped. `--case` (repeatable) runs the cases it names, `<case>` or `<pack>/<case>`; a name that is no case is an error that names the cases there are, and one that names an eval an error that says it is one. The command exits with 0 when every case passed, else 1, an inconclusive case included. With `--json`, stdout has one object, `{"ok", "packs": [{"name", "hash", "evals_skipped", "cases": [{"name", "test", "status", "expected", "got", "documents": {"missing", "unexpected", "differ"}, "logs", "why"}]}], "passed", "failed", "inconclusive"}` (`status` `passed`, `failed` or `inconclusive`; `why` for an inconclusive case only), and nothing on stderr. Like `check`, it reads and makes no Clax home, starts and reaches no daemon and uses no network. Its cases run in the developer's own process and are charged to no one; the same cases a publish runs are metered and charged to whoever pays for the publish (`docs/contract.md`, "Pack tests"). `clax publish` of a clax whose packs' tests fail (`tests_failed`, `tests_inconclusive`) says each case the daemon's refusal lists the same way, on stderr after its `error:` line, and with `--json` prints the daemon's whole error on stdout. A version whose packs pass is published as any other version: a pack is part of the clax's source and needs no approval, and the next new run binds it (the reference's section 9.1).


A version that brings a pack in or changes it, whose cases have no result on this build yet, is published in two parts (`docs/superpowers/specs/2026-12-03-proposed-versions-design.md`): it is first *proposed*, its files kept apart from the clax's versions (beside its assets, never in its git repository, so no one fetching the repository sees them) while its cases run outside everything else the clax is doing, and it becomes the next version when they pass and the version it was based on is still current; else it is refused and gets no version number (`tests_failed`, `tests_inconclusive`, `conflict` when another version was published on its base first, `credits_exhausted`). The current version, page and pack, keeps serving meanwhile. A publish with no new or changed pack to test is published at once, as any version. `POST /api/artifacts/<id>/versions` waits for a proposed version's outcome and answers as a publish always has (201 with the version, now carrying `candidate: {id, state, base}`, or the refusal), so `clax publish`, the MCP `publish` tool and the Pi plugin are unchanged; sent with `Prefer: respond-async` it answers 202 with the candidate at once, and its `candidate` events and `GET /api/artifacts/<id>/candidates/<cid>` say how it ends. A ClaxBot run's `draft.publish` of such a version waits on it too: the run is parked (it holds no driver, sandbox or charge meanwhile), the cases are charged on the run's step, and the script is answered the version or the refusal when it settles, after a restart of the daemon or an eviction of the hosted Worker as well. While a version is proposed, the artifact view's version menu shows it above the current version, "Proposed by you · checking, 0 of 1 checks", updated live, and a refused one stays there with its reason and first failing case while its files are kept (thirty days); each opens in Inspect's Checks tab, which lists the candidate's checks with their cases, result and cost, and a version's own re-tests on a new build.

`clax pack eval <artifact> <pack> [--case <name>]… [--tier <tier>]… [--trials <n>] [--yes] [--json]` runs the evals of a pack of a clax (the reference's section 7.7): each case's agent with a model, on a scratch store of its own seeded from the case's fixture, never the clax's documents, its page operations answered by the case's `page` script. Unlike `check` and `test` it needs the daemon, which holds the model key and the credits, and asks it as the other commands do (`POST /api/artifacts/<id>/packs/<pack>/evals`, then `GET …/evals/<eval>?wait_ms=` until it ends); the owner and the owner's agents may, on a local daemon or the hosted Worker where it runs packs (a hosted native daemon runs no evals). It runs the evals of the pack in the clax's current version, at its hash; a clax whose current version has no such pack is refused `no_pack`, and a pack whose tests have not passed on this build `tests_failed` or `tests_inconclusive`, as any new run is. Before anything runs it says what it will make and the most it may spend (`board@sha256:3f9a… on 0.7.1+lib.1+quickjs, 1 case, tiers quick default`, `4 runs, at most 800 credits`: each run is held to its `max_run_credits`) and asks to go on, unless `--yes`; the start names that plan, and the daemon refuses it (`plan_changed`) when the plan it would make has changed since. Then a line for each trial as it ends (`groom quick trial 1: FAIL`), one line a case (`groom  quick 0/2 FAIL   default 2/2 ok   cheapest passing: default`), under it each failing trial's first failure (`  quick trial 1: expect.documents[0]: cards where {"column":"Backlog"}: count 1, got 3`), and last `<n> of <m> evals pass at some tier; <credits> credits spent`. Every trial is a run of yours, paid for in your credits, in the driver's eval lane (`[bot] eval_concurrency`), and a start whose runs would take you past the live runs a person may have (16) is refused. `--case` runs only those cases; `--tier` chooses among each case's own tiers (a case with none of them is left out, and only the tiers that run are checked against the models this Clax has); `--trials` runs that many trials at each tier instead of each case's (a case then needs as many to pass as it says, at most that many). Your runs of other evals that have not ended count against the 16 only when the eval starts, not in the plan. On `plan_changed` (the current version's hash or the most the runs may spend changed since the plan was said), or `pack_changed` (it changed while the eval started), run the command again. An eval cancelled while it runs is followed until each trial it stopped is judged, every trial is said, and a line says `the eval was cancelled: each trial it stopped is inconclusive`; when the clax is deleted its evals stop at once and go, and the command says the eval is gone. It exits with 0 when every case passes at some tier, else 1. With `--json` (which needs `--yes`), stdout has one object, `{"ok", "eval", "pack", "hash", "build", "status", "cases": [{"name", "tiers": [{"tier", "trials", "passed", "failed", "inconclusive", "status", "failures"}], "cheapest"}], "credits_milli"}`.

A host registers its surface with the local daemon at run time, with the daemon's token (`docs/contract.md`, "ClaxBot surfaces"). `GET /api/bot/surfaces` (with the daemon's token, `Authorization: Bearer <token>`) shows what is registered now, in the order it was first registered: each surface's `name`, its `registration` ID, the `hash` of its definition, whether its host is `connected` (serving it now, or within the last 15 seconds), the operations `withheld` from every run and why, and when it was registered and last served. A registration whose host has not served it for about five minutes after it stopped being connected is dropped from the list, and none is held across a restart of the daemon; its host comes back by registering again with its ID, and the calls that waited for it are still there. A call of a host that is listed and not connected waits for it until the call's deadline (30 seconds, or 24 hours for an operation that waits) and is sent when it serves again; at the deadline the script is thrown `unavailable`.

A new artifact needs a title: `--title`, or else the page's `<title>`. Updates keep the current title unless `--title` is given.

Tags sort the gallery. The owner keeps one list of them, each a name, a colour (`gray`, `red`, `orange`, `yellow`, `green`, `teal`, `blue`, `purple`, `pink` or `brown`) and an optional description: `clax tags create design --colour blue --description "Waiting on a design pass"`, `clax tags edit design --name "Design review"` (the artifacts carrying it follow the rename), `clax tags delete design` (removes it from every artifact). Anyone who may see an artifact sees its tags. The owner tags any artifact, and a person the artifacts they made; agents apply existing tags (`clax publish page.html --tags design,draft`, or the `tag` tool) and never make one: a tag that is not on the list is refused, naming the ones that are.

The artifact view's More › Inspect opens the clax's Inspect page, `/inspect/<id>`: what the clax is, what it holds and what it has done, read-only, in five tabs. Files is every file of the current version (or of any earlier version, chosen from the list) as a tree, `packs/…` included; a file opens to what is stored, source as text with line numbers, a raster image as the image, anything else by its size and type, and any file can be compared between two versions, so a change to a pack reads as an ordinary file diff. Checks is the current version's re-tests on new builds and each proposed version (see the paragraph on proposed versions above) with its checks, their cases, result and cost, and its files compared with its base version as Files compares two versions; it follows a proposed version's checks live, and says how many of its files are withheld from you where you may not see who proposed it. Declares is its capabilities, each in force or waiting for approval, and each pack of the current version (`GET /api/artifacts/<id>/packs`) with its hash and Pack API version, its tests on this build and whether a new run binds it (and why not), its needs, operations and dependencies, and the agents and skills its files define (each agent with the lowest level that may start it, its file's `start`), each agent with who last wrote its words (the version that last changed its agent file or its words file, and whether a person, a person's agent or a ClaxBot run published it: words a ClaxBot run wrote are said to be no person's, since they become the system prompt of everyone's runs of that agent); and each older pack that runs which have not ended still use, with how many. A pack needs no approval: it is part of the clax's source. Data is its documents by collection, a page at a time, and its long-lived states with their parts' names and versions. Runs is every ClaxBot run on it you may see, newest first (a thread's, an agent's, one its page started, an eval's trial), with who it was for, how it ended and what it cost; a run opens to its steps as the run panel shows them, and under each call of a pack operation a count ("4 inner calls, 1 log line") opens to what its library did: each `db.*` call it made with what it named (a collection or a document's path, a batch's writes by kind, never a value) and how it went, a call of another pack's library with that library's calls beneath it, its console lines and the compute charged. A reader of the clax sees the inner calls' operations and outcomes alone, as they see the script's calls. Each part shows only what you may read: the owner sees everything, someone else what their rights let them (Declares's capabilities are for whoever approves them, its packs for whoever may read the clax's files, the list of collections for the owner, the long-lived states for whoever may start a run on them; an agent's run is its person's and admins'). The address holds the tab and what is open in it, so a view can be linked and reloaded. On a hosted Clax, Inspect is for signed-in members.

To serve connected people on the LAN, stop a running daemon first, then run `clax serve --bind 0.0.0.0`. A local daemon serves this machine: from another machine it answers only connected people's machines and browsers (People, below), and refuses anyone else (403 `forbidden_host`). Each artifact's page is served on its own site, `http://<artifact ID>.localhost:<port>`, which resolves on this machine alone, so the pages themselves open only here; a connected person's browser on another machine has the inbox, People and the comments, not the pages.

To serve the internet (hosted mode), put the daemon behind a proxy that terminates TLS and keeps the `Host` header, and name its public origin in `config.toml`:

```toml
[hosted]
public_origin = "https://clax.example"   # https, or http on localhost for development
site_domain = "clax-sites.example"       # each artifact is served at https://<artifact ID>.clax-sites.example; required to serve sites, no default
setup_secret_env = "CLAX_SETUP_SECRET"   # the default: the variable the setup secret is read from
behind_cloudflare = false                # true when Cloudflare is in front: clients are counted by CF-Connecting-IP
# Terms of Service and a Privacy Policy, optional: your own documents...
terms_url = "https://clax.example/legal/terms"
privacy_url = "https://clax.example/legal/privacy"
legal_version = "2026-10-19"             # what people agree to; change it to ask everyone again
# ...or, on the service Empathic operates, the ones in docs/legal: legal = "bundled"
# The Clax app, optional: the app links that open /a/<id>/get in it, and its store pages
app_links = { apple_team_id = "ABCDE12345", android_package = "dev.empathic.clax", android_sha256 = "AB:CD:…" }
stores = { ios = "https://apps.apple.com/app/…", android = "https://play.google.com/store/apps/details?id=dev.empathic.clax" }
```

`site_domain` is required for a hosted daemon to serve sites: there is no hosted default (`<ID>.localhost` is the local daemon's). The site domain is a domain of its own, neither the public host nor under it nor above it: point a wildcard DNS record (`*.clax-sites.example`) at the proxy, give it a certificate whose hosts include `*.clax-sites.example`, and have the proxy pass those hosts to the daemon too. Each artifact's page and its runtime are served on its own host, which only those its access allows can read (`crates/clax-worker/README.md`, "DNS for the public host and the site domain", describes the same on Cloudflare; `docs/hosted/public-suffix.md`, listing the domain on the Public Suffix List).

Start the daemon with the secret in that variable and open `https://clax.example/setup` to make the first person, the owner; without a secret, setup stays closed. From then on people sign in through the browser: the owner invites a person in Settings, People (a link, `/join/<code>`, good for a day), a signed-in person makes a one-use, ten-minute sign-in link for another device and agent tokens for their remote agents, and the owner shares a page by link, where anyone may read it and, once they give a name, comment as a guest. Nothing is served as "this machine" in hosted mode (the owner's browser holds a token of its session's, never the daemon token), a person's rights limit their browser as they limit their agents, a page's content is served only on its artifact's own host under `site_domain`, to those its access allows, setup, sign-in codes and guest names are rate-limited per client address, sign-ins and sign-outs are in the audit journal, and a bad `[hosted]` table stops the daemon from starting. Client addresses are the connection's peer unless `behind_cloudflare` is set: behind a proxy on the same machine every client is the proxy's loopback address, so they share one address's limits and its 128 streams and sockets, and the daemon logs a warning the first time it sees such a request. The Chrome extension works only with a local daemon, never a hosted one, and a hosted daemon shows live pages only to the owner (their browser and the daemon token). With Terms of Service and a Privacy Policy set, the sign-in, join and setup pages say that signing in agrees to them, each such sign-in records the person's agreement to `legal_version`, a signed-in person who has not agreed to it is asked once, and the gallery, People and the artifact view's more menu link both; without them, nothing is shown or asked. `legal = "bundled"` serves `docs/legal`'s documents at `/terms` and `/privacy`: they are Empathic's, for the service it operates.

A hosted Clax counts visits to each artifact's site (site analytics): every page load reports one page view to the site itself, never to another host, and nothing is counted on a Clax on your machine. Whoever administers an artifact reads its numbers in the artifact view's More › Analytics…: daily visitors, page views, median load time, a chart of visits per day marked where each version was published, and the pages, referring sites, countries, devices and versions viewed, over 7 days, 30 days, 90 days or 13 months of UTC days. A visitor is counted at most once a day by a hash that changes daily; no address, cookie or User-Agent is kept, and a browser that sends Global Privacy Control is not counted. The panel's Stop counting visits turns it off for that artifact at once, keeping what was counted (Count visits turns it on again); totals are kept 13 months. The routes and what is counted are in `docs/contract.md` ("Security model", Site analytics).

An agent connects to a hosted Clax (clax.dev among them) as its person, with an agent token: in Settings, Agents & machines, under Agent tokens, Create token shows the token once, with the lines that add it to Claude Code (`claude mcp add --transport http clax <MCP URL> --header "Authorization: Bearer <token>"`), to Codex (an `[mcp_servers.clax]` table for `~/.codex/config.toml`) and to Grok Build (`grok mcp add --transport http clax_hosted <MCP URL> --header "Authorization: Bearer <token>"`; the name `clax_hosted` keeps it apart from the plugins' `clax` and `clax_grok` servers). Pi has no built-in MCP support, so its extension cannot take a token: it works with a Clax on your machine (or one it is connected to with `clax connect`), and that Clax publishes to clax.dev (Publishing to a public Clax, below). The plugins are for a Clax on your machine; with a token alone, an agent gets the tools without the `clax` skill or the plugin's hooks.

A new person's gallery on a hosted Clax starts with the Clax Quickstart, a pinned page of theirs that walks from sign-in to a first comment round trip. The site seeds it at the person's first sign-in (GitHub or a sign-in link) or when they accept an invite, into a gallery that never held an artifact. A local home is not seeded: its gallery starts empty, and a quickstart an earlier build seeded there stays. While nobody has touched a quickstart, each later sign-in (on a hosted Clax) and each start (for one a local home holds) moves it to the release this Clax ships, as a new version labelled `Quickstart <release>`; the first comment thread on it, a version or a change of its capabilities by anyone else, or an approval or withdrawal by a person stops its updates for good. `[gallery] quickstart = false` in `config.toml` (or `CLAX_GALLERY__QUICKSTART=false`) turns seeding and updates off.

The same page is a hosted Clax's landing page: a visitor who is not signed in and opens the site's root (`https://clax.dev/`) is sent to `/start/`, where the site shows the shell's minimal chrome (its header, with Sign in, or Your gallery once signed in; no threads or comments) around the quickstart this release carries, served as it ships at `/start/index.html`. Its Sign in with GitHub signs in on that site, in the same window. The page's reel (`/start/reel.mp4` and `reel-poster.jpg`) is served from wherever the Worker's `REEL_URL` and `REEL_POSTER_URL` name: Cloudflare Stream on clax.dev, the dev server itself under `just clax-dev-local`; without them the page shows no player. The quickstart seeded into a person's gallery plays the same reel: its site sends a request for `reel.mp4` or `reel-poster.jpg`, which the shipped copy does not carry, to the same place. The gallery's other pages (`/inbox`, `/settings`, …) still send such a visitor to `/signin`. A build without the quickstart, or a daemon with `[gallery] quickstart = false`, has no landing page: the root sends a signed-out visitor to `/signin`, and `/start/` is 404.

`app_links` and `stores` concern the Clax app, and every key is optional. `apple_team_id` (10 uppercase letters and digits, the team that signs the app) serves `/.well-known/apple-app-site-association` for `<team>.dev.empathic.clax`; `android_package` and `android_sha256` (the signing certificate's SHA-256 fingerprint, 32 hex bytes joined by `:`), given together, serve `/.well-known/assetlinks.json`. With them, a Get in Clax link (`/a/<id>/get`) opens in the Clax app on iPhone, iPad and Android; without them those files are 404 and the link opens the get page in the browser. `stores.ios` and `stores.android`, `https://` URLs, are offered on that page to someone without the app. App links work only for the domains the app's build declares, clax.dev alone; any other hosted Clax's get page offers Open in Clax (`clax:get?url=…`, on every platform) and Download .clax. The Cloudflare Worker reads the same settings from `APPLE_TEAM_ID`, `ANDROID_PACKAGE`, `ANDROID_SHA256`, `IOS_STORE_URL` and `ANDROID_STORE_URL` (`crates/clax-worker/README.md`).

### Settings

The gear at the end of the gallery's header opens Settings (`/settings`):
everything you set about yourself here and, for the owner and admins,
about this Clax. It shows the owner and connected people; each sees only
the screens that are theirs.

| Group | Screen | What is on it |
|---|---|---|
| You | Account | Who this browser is signed in as, sign-in links for your other devices, your devices, signing out (a hosted Clax) |
| | Agents & machines | Your agents and the machines they run on, what each may do, who reaches them, and, on a hosted Clax, your agent tokens |
| | Shared links | The pages shared by link and what each link allows (a hosted Clax) |
| | Your ClaxBot | Your credits this week, your own model key, web access, your runs |
| | Confirmations | Whether confirming takes a passkey, and your passkeys (a Clax on your machine) |
| People | People | The owner's: invites, connection requests, guests, each person's rights, machines and agents, revoked people |
| | Roles & ClaxBot access | Admins', with ClaxBot: who is an admin, who may use ClaxBot, weekly credits |
| ClaxBot | Model provider, Web access, Pricing, Usage | Admins', with ClaxBot |
| System | Configuration | `config.toml`, field by field (a Clax on your machine) |
| | Remotes | The instances you answered Never for (a Clax on your machine) |
| | Audit log | What happened here, newest first |

On a hosted Clax, **Sign out** ends Settings' navigation and its overview,
on every screen; nothing else in the header signs you out.

Each screen has its own address (`/settings/<screen>`, such as
`/settings/people`), and a section of one its own (`/settings/agents#ht-h`
is Agent tokens). The pages these screens were before, `/people`, `/admin`
(with its `?tab=`), `/me` and `/audit`, go to them.

**Search.** `/settings` leads with a search over every screen and what is
on it, by title and by the words people look for ("api key" finds Agent
tokens); a result says where it is and opens at its section. **Cmd+K**
(Ctrl+K) opens the same search over any page of the gallery, listing every
screen before you type, so it also takes you anywhere in Settings by
name: arrow keys move, Enter opens, Escape closes. It also finds what
lives on the Queues and Tags pages (a queue's members and service grants,
managing tags).

### People

Other people can connect to your Clax, each with their own machines and
agents. Use a trusted LAN: Clax traffic is not encrypted, so anyone on the
network can read pages and comments as they travel, and a sniffed browser
cookie acts as its person in the browser.

- **Inviting.** Serve on the LAN, open Settings, People (`/settings/people`) in your browser
  and choose **Invite a person**. Give them the command it shows, `clax
  connect http://<your LAN address>:<port>/i/<code>`: it works once, within
  24 hours. They run it on their machine, with Clax installed. An invite
  can also add another machine of yours.
- **Asking.** Someone can instead run `clax connect http://<IP>:<port>`.
  It shows a code and waits up to 10 minutes; a connection request comes
  to your inbox, and you approve it there with the code their machine
  shows, a name and the rights to give them (Reader, Collaborator or
  Full).
- **After connecting.** `clax connect` opens their browser signed in as
  them and asks whether your comments and pages may reach their agents.
  Their agents then publish, reply, resolve and write page data with the
  rights you gave, each on a key that never leaves their machine. `clax
  connect --status` checks the connection and `clax connect --off`
  disconnects it.
- **Agents.** Every agent has a name (from its repository and branch),
  shown wherever it appears, with its person beside it when it is someone
  else's. `@<name>` in a comment sends the thread to that agent. People
  shows each person's agents. An agent's person, or you, can rename it.
  Its person can narrow what it may do. You can raise it anywhere, and the
  creator of an artifact can raise it on that artifact.
- **Approvals.** What another person wrote is withheld from your agents
  until you approve them: for one thread, one page or everywhere. When a
  thread is sent to your agent, or your agent asks, an approval card comes
  to your inbox and shows above the thread. The card offers "Allow this
  thread", "Always allow … on this page", "Always allow … everywhere" or
  "Decline", and the thread reads "waiting for your approval" until you
  decide. People lists who reaches your agents and lets you revoke an
  approval. Approving happens only in a browser: `clax approvals` lists,
  and prints the People link.
- **Viewers who are not connected.** A browser on another machine that is
  not a connected person's is refused. Comments from viewers who are not
  connected people (a hosted daemon's guests) reach your agents without
  asking; the switch in People turns that off.
- **Revoking.** Revoking a person or one of their machines in People ends
  their agents' sessions at once. Their browser on another machine is
  refused from then on, and what they wrote stays theirs.

### Publishing to a public Clax

Your Clax can publish artifacts to a hosted one (a daemon in hosted mode, or
the Cloudflare Worker), where they get a public link; nothing changes for
your local Clax or its plugins until you add one.

```
clax remote add https://clax.example   # sign this Clax in there; approve it in the browser
clax remote list                       # which public Clax instances it is signed in to, and as whom
clax push <ID>                         # publish an artifact there, or push its new versions
clax push <ID> --to clax.example       # name the public Clax when there are several
clax push <ID> --follow                # also let agents push its new versions without asking
clax push <ID> --fork                  # the public copy moved: push onto a fork of it
clax push <ID> --new                   # or publish it again as a new public artifact
clax remote comments <ID> download-only  # keep threads started here local (two-way is the default)
clax remote unlink <ID>                # end an artifact's link; its threads stay here, read-only
clax remote remove clax.example        # forget it, revoking its token there
```

`clax remote add` asks the public Clax for a sign-in naming this machine,
prints a code and opens its approval page. Signed in there as the person to
publish as, check the code and approve: this Clax receives an agent token of
yours, which Settings, Agents & machines there lists (named `Clax on <host name>`) and
revokes. Codes last ten minutes and work once.

An agent cannot add a remote (`clax remote add` under a harness answers
"This is for people, not agents: open … in a browser; agents: use `clax
remote request <url>`."). It asks instead:

```bash
clax remote request https://clax.example/a/7q3k9mzx2b4t --reason "to read the launch plan"
```

The person sees one card in the inbox (and in the agent's thread when it
was working in one): "<agent> wants to connect to <name> (<origin>) to
read <url>", with **Connect** (this Clax's device sign-in, approved on the
other instance in a new tab), **Not now** (no new request for a day) and
**Never for this instance** (muted until unmuted in Settings, Remotes).
The command asks as the agent's own Clax session, which it finds from the
harness (its session variable, else its process), or `--session`; it waits
(600 s, 50 s under Codex, or `--wait`) and prints the answer: `connected`,
`dismissed`, `muted`, `not_now` or `expired`, or `open` while the person
has not answered. Agents with the MCP tools use
`connect_instance` instead.

### Reading another Clax from an agent

Give an agent a page's URL on another Clax instance (clax.dev, a team's
own, or a colleague's) and its tools work on it there. Before this Clax is
connected to that instance, `read`, `comments_read` and `watch` answer
`remote_sign_in_required`, naming the instance and the `connect_instance`
tool; a private page there answers anyone else not found, with a hint to
sign in or to connect. The agent then calls `connect_instance` with the
URL and a reason, and waits:

1. The connection request appears as a card in your inbox, naming the
   agent, the instance and the page.
2. You press **Connect** in your browser. While any agent of yours is
   live, the daemon token alone cannot answer it: it is your browser's
   decision (and, with passkeys turned on in Settings, your passkey's).
3. A tab opens on the other instance's device sign-in. Signed in there as
   the person to read as, check the code and approve.
4. `connect_instance` answers `connected`.

From then on the agent reads that instance's pages through your Clax, as
the person who approved: `read`, `open` and the comment tools answer as
for a local artifact, with the page's address there and the instance's
name, and anything that would change a page there (`publish`, `db_*`,
`delete`, …) answers `not_on_remote`. `watch` follows the page: the agent
appears there by its name, so a person there can send it a thread, and
what they send reaches it here as a local comment does (`wait_for_feedback`,
the `follow_command` the watch answers, channel notifications). Revoking
this machine's token in Settings, Agents & machines there signs it out; the next
call answers `remote_sign_in_required` again.

Nothing of this needs the other instance to be on the internet: one on
this machine (`just clax-dev-local`) connects over `http`, as loopback is
allowed; any other is `https`.

A push publishes every version the public copy has not had, in order, with
its label, note and files. The public versions are yours there: each names
the local agent that made it, and the ones you published by hand read as
yours by hand. An asset a pushed page loads by the address Clax gave it
(`/_blob/<ID>`) is uploaded to the public copy and the page's references
rewritten to its address there; other assets stay on your machine. A push whose answer was lost can be sent
again: the public Clax answers the version it already made. When an
automatic push (`--follow`) is refused, your inbox says why.
If someone published on the public copy since your last push, the push is
refused and nothing is overwritten: push onto a fork of it, or as a new
artifact.

Once pushed, the artifact's comment threads are linked both ways: a comment
on the public copy shows up on your local page tagged with where it came
from and who wrote it there, reaches your agents as a local comment does
(`wait_for_feedback`, channel notifications), and their replies and resolves
go back to the public thread, once each. Threads you start locally go up
too, as you, unless the link is download only (a thread started while it
is download only stays local, even once it is two-way again). While the
public Clax cannot be reached, what you write waits, marked "Sending…",
then "Not sent" with Retry after five minutes; nothing local waits on it.

On an artifact's page, Publish to `<host>` does the same in the browser
(and Push v`<N>` once it is public, beside a link to its public copy). Your
Clax shows it on every artifact, even before it is signed in anywhere: then
it reads Publish to clax.dev, and pressing it signs this Clax in there
first, as `clax remote add https://clax.dev` does: the tab goes to the
approval page there, and once you approve it comes back to the artifact
with the Publish dialog open, asking to publish (or saying the sign-in was
declined). A public Clax too old to send you back leaves the approval page
to a link in the dialog, which waits for your approval. An
agent publishes with the `publish_public` tool, which asks you first: the
question waits in your inbox beside the artifact, and only your answer in
the browser or the extension counts. Choose Publish and push new versions
to let that artifact's later versions go out without asking again.

### Apps on clax.dev, from the Clax app

The Clax app publishes your apps to a hosted Clax (clax.dev, or another),
shares them there, and gets them onto your other devices and other
people's. `docs/contract.md` ("Sharing apps", **Linked apps**; "Publishing
to a public Clax", **Apps from the Clax app**) has the details.

- **Connect.** Settings › Sharing › clax.dev › Connect (it also starts the
  first time you choose Publish to clax.dev… or Get my apps). The app
  shows a code and opens the approval page; signed in there, check the
  code and approve. The app is then a device of yours there: Settings, Account lists
  it under Devices, where you can revoke it, and it may also change who can
  see your pages and whether anyone may comment on them. Disconnect
  forgets clax.dev here and asks it to revoke the device; when clax.dev
  can't be reached, the app is disconnected all the same and the device
  stays listed there, under Settings, Account, Devices, until you revoke it there.
  Your public copies stay up.
- **Publish.** Publish to clax.dev… on an app's long-press menu, or on its
  Overview. The first publish shows what goes up (the version, its files)
  and what stays here (earlier versions, threads, your API key, and your
  data unless you turn on Include my data; later versions go up without
  your data). The app goes up Restricted,
  only you until you share it, with comments off. Later versions go up
  only when you publish them (tap the "↑ v<N> here" pill on the app's
  screen, or pick a version in Versions), or each as it lands with
  Publish new versions set to Automatically. Unpublish… on Overview deletes the public
  copy; copies people installed keep working without updates.
- **Share.** Share… (after publishing, on Overview and the long-press
  menu) works as the Share dialog on clax.dev, and changes the same
  setting: add people by GitHub login with Can view, Can comment or Can
  edit, set General access (Restricted, Anyone with the link, Public), copy
  the link, and turn Comments on or off. People with Can edit may publish
  new versions too; only you, as its owner or maker, share it.
- **Get.** Get my apps (in the home screen's More menu and its empty state;
  on the Mac also File › Get My Apps… and the home toolbar)
  lists the apps you published there and the ones shared with you, to
  pick and bring down; they come without their data. A Get in Clax link
  does the same for one app. Each app you get is linked to its public
  copy: the app checks it when it comes to the front (at most every 15
  minutes) and when you open the app, and an update shows ↓ and "v<N> is
  ready" with Update. Nothing changes until you choose Update, or turn on
  Update automatically for that app, which still asks when an update needs
  a new permission. An update that fails its checks on your data leaves
  your app as it was and, when you may comment there, offers Tell @owner.
- **Someone else's app.** Before Claude first reads an app someone else
  wrote, to change it or to combine versions, the app asks "Claude reads
  what <author> wrote": an app's code and content can sway what Claude
  does, so continue only if you trust its author. It asks once per app
  and author, and again if someone else publishes it. When you change an
  app you got, its Overview card reads ⑂ Changed here: it is your fork
  until you take an update, and an update offers Update (replaces your changes),
  Keep mine, or Bring v<N> into mine, where Claude adds the update to your
  version. **Publish fork…** puts your version up as a new app of your own,
  named "<title> (yours)" unless you rename it.
- **Changed in both places.** When a version is published on the copy
  (from another device or the web) after one you have not published here,
  its Overview card reads ⑂ Changed in both places (the pill on its
  screen, Diverged), and Resolve… offers: ask Claude to combine them, take the public version (yours stay in Versions), or
  publish yours as a new app.

On clax.dev, a published app's page shows its byline ("v8 by @editor ·
by @owner"), installs and forks, and **Get in Clax**, which opens its get
page, `/a/<id>/get`. On a phone with the app the link opens it in the
app; on a computer the page shows a QR code to scan with the phone, Open
in Clax (which the Mac app takes), Download .clax, and the store pages
for someone without the app. A page made on the web, with no version
published from the app, is not an app: its get page says so.

## Use from an agent

Each harness gets the same forty-six tools (`publish`, `read`, `list`, `delete`, `open`, `pin`, `unpin`, `tag`, `tags`, `fork`, `asset_upload`, `status`, `comments_read`, `comments_reply`, `comments_resolve`, `comments_handoff`, `watch`, `wait_for_feedback`, `working`, `draft`, `git_remote`, `ask`, `where_to_ask`, `connect_instance`, `publish_public`, `db_get`, `db_list`, `db_query`, `db_set`, `db_update`, `db_delete`, `db_str_replace`, `db_batch`, `agent_start`, `agent_run`, `agent_cancel`, `queue_list`, `queue_claim`, `queue_renew`, `queue_release`, `queue_reply`, `queue_resolve`, `queue_get`, `queue_fix`, `queue_watch`, `queue_request`) and the `clax` skill. Install the plugin for each harness (see Install); plugin details: [plugins/claude-code/README.md](../plugins/claude-code/README.md), [plugins/clax/README.md](../plugins/clax/README.md), [plugins/pi/README.md](../plugins/pi/README.md), [plugins/clax-grok/README.md](../plugins/clax-grok/README.md), [plugins/clax-antigravity/README.md](../plugins/clax-antigravity/README.md).

The plugins run `CLAX_BIN`, else the `bin` setting, else the release they
pin (see "Which clax the plugins run"). `status` and `clax doctor --agent`
report the binary and its version. `~/.clax/logs/hooks.log` has a line for
every hook run, every MCP start and every install.

Comments wake an idle Codex or Pi session on their own. An idle Claude Code
session wakes in one of two ways. Launched with
`claude --dangerously-load-development-channels plugin:clax@clax` (Claude
Code channels, a research preview: CLI only, claude.ai or Console login,
and on Team and Enterprise an Owner must turn channels on), Clax sends it
a notice through the channel. Otherwise the skill keeps a background
`clax feedback follow --once` running after a publish, and its exit wakes
the session. A notice only points at the comment. The comment itself still
arrives once, through the next clax tool call, the end of the turn, or
`wait_for_feedback`. `status` and `clax doctor --agent claude` show which
path a session uses. An idle Antigravity conversation wakes while it has a
`wait_for_feedback` call open: Antigravity runs that tool in the
background, and the skill keeps one open after a publish or watch, so a
comment finishes it and starts a turn. A one-shot `agy -p` run that opens
such a wait does not exit until the wait ends.

## Documentation

[docs/contract.md](contract.md) is the contract for agents and integrators: every tool's arguments, results and error codes, how sessions are identified per harness, the page contract, the security model, and what is not yet available.

[docs/feedback.md](feedback.md) is the guide to report queues for a product of your own: its users report problems from inside the app with a screenshot and what their browser knew, and your agents work them through `clax queue` and the `queue_*` tools until the reporter says the fix works.

[docs/kubernetes.md](kubernetes.md) deploys hosted Clax instances on Kubernetes, each on its shard pod's volume and scaled across pods (`clax-fleet`, `deploy/k8s`).

## Upgrading

Pages viewed before this version may still be cached by the browser (older daemons marked supporting HTML pages immutable, and Chrome can keep serving such a copy inside the artifact frame even after "Clear site data"). After upgrading from such a daemon, clear "Cached images and files" for "All time" once, at chrome://settings/clearBrowserData. From this version on, every HTML page is revalidated on each load and the bridge URL names its version, so upgrades never need this.

### From an earlier source install

Earlier versions guessed which `clax` to run: from `PATH`, `~/.local/bin`,
`~/.clax/bin`, or a checkout's `target/`. Now the plugins run `CLAX_BIN`,
else the `bin` setting, else the release they pin, and never look on `PATH`.
In the checkout, run `just install`, which also sets the `bin` setting to
the installed build.
It re-registers every harness from `~/.clax/marketplace/`, which replaces
registrations that pointed at an old or moved checkout, and removes those
under Clax's previous name. Then remove binaries that nothing should run:
check `which -a clax`, and delete an old `~/.local/bin/clax` or
`~/.clax/bin/clax`. The plugins no longer read `CLAX_SOURCE_DIR`; unset it
wherever you set it. Check with `clax doctor --agent <claude|codex|pi|grok|antigravity>`.

A newer daemon is never replaced by an older `clax`. After installing an
older version, run `clax stop` once. An older daemon is replaced by the
plugins' MCP server (every harness's but Pi's) and by `clax serve`, not by Pi or
the other CLI commands, so after an upgrade that came from `install.sh`, a
machine that uses only Pi or the CLI keeps the older daemon until `clax
stop`. `just install` stops it itself.

### Where a home keeps its artifacts' versions

A home keeps every artifact's versions in git, as the hosted Clax does:
one repository per artifact, version `n` one commit on `main` tagged
`v<n>`, all of them in one SQLite database, `<home>/repos.db` (`~/.clax/repos.db`).
Each file is stored once however many versions carry it, and a fork
shares its source's files. Assets, clip images, ClaxBot run content and
each artifact's app data stay files under `<home>/artifacts/<id>/` and
`<home>/blobs/`. The files of a version are no longer plain files on
disk: `clax read`, the artifact's site and the API read them;
`repos.db`'s `git_objects` table holds each git object whole for anyone
who reads it with SQLite. When a local agent is handed a file of a
version to open (a live page's snapshot), Clax writes that file once
under `<home>/checkouts/`, which can be removed at any time.

Back up a home by copying the directory while the daemon is stopped
(`clax stop`); while it runs, copy `clax.db` and `repos.db` with SQLite's
backup (`sqlite3 ~/.clax/repos.db ".backup /elsewhere/repos.db"`), as a
copy of a database being written may be torn.

**After upgrading from a build that kept versions in files**
(`<home>/artifacts/<id>/versions/<n>/`), the daemon moves each artifact's
versions into git when it starts, one artifact at a time, in the
background: every version's files are checked against the sizes and
SHA-256 hashes the database recorded, written into a repository under a
staging name with their numbers, notes, publishers and publish times,
read back and compared byte for byte, and only then does one transaction
make the repository the artifact's. An artifact whose files do not match
its records stays in files and keeps working as before; `clax doctor`
(its `content_store` line) and `clax content` name it and why, and the
daemon tries again at each start. A move cut short by a crash leaves the
artifact wholly in files and starts over at the next start.

The move never deletes anything. A moved artifact's old
`versions/` directory stays, with a `MOVED` note in it, until you run
`clax content cleanup` (`--dry-run` first lists what it would remove),
which checks each old file against git once more and keeps any that
differ. Until then the home needs room for both: `repos.db` is at most
the size of the old `versions/` directories, usually much less, since a
file carried through many versions is stored once.

`config.toml`'s `[content] store = "files"` (or
`CLAX_CONTENT__STORE=files`) keeps new artifacts' versions in files, as
before, and moves none; an artifact already moved stays in git.

**Going back to an older build:** a build before this change refuses the
home (its database is "newer than this clax knows; upgrade clax") rather
than look for versions that moved. To go back, restore the home from a
backup taken before the upgrade. A build also refuses a `repos.db` a
later build wrote.

## Developing Clax

Checks and builds run with Bazel when Bazelisk is installed and with Cargo
and pnpm otherwise; `docs/bazel.md` has which recipe runs what, the
`-native` twins, `just bazel-sync` and `just bazel-gc`.

The Rust workspace is layered, each crate depending only on the crates
above it: `clax-core` (shared types and pure rules), then `clax-store` (the
SQLite store), `clax-sample`, `clax-mcp` and `clax-hooks`; `clax-realtime`
(in-memory delivery); `clax-http` (what every route shares); `clax-server`
(the routes and `serve()`); `clax-commands` (every subcommand);
`clax-embedded` (the files the binary carries); and `clax-cli`, the binary
that wires them together. Test support is `clax-testkit` (the in-process
test daemon, for integration tests only) and `clax-fake-exe`. Beside
`clax-core` sit `clax-rt` (the async runtime seam: tokio natively, a
Worker's event loop on wasm32) and `clax-git` (git objects, packs and smart
HTTP, without I/O), with `clax-content-git` (artifact content kept in git)
over both; `clax-bot-sandbox` (the contract of ClaxBot's code-mode
sandbox and the conformance suite every sandbox passes, for both targets, over `clax-stack`, which runs oxc's recursive parser of a script, and `clax-pack`'s of a library, on a thread whose stack is sized from the text, and on wasm32 in `clax-checker`, a wasm module of their own that the Worker runs in an instance apart from its own) and `clax-surface` (ClaxBot surface definitions: their model, the readers of the `.d.ts` and manifest notations, checks and printers, for both targets)
depend on no workspace crate (`clax-commands` reads surface definitions through `clax-surface`, for `clax bot surface`); `clax-pack` (a clax's packs, the Pack API: their files' model, static checks and hash, for both targets) sits over `clax-core` and `clax-surface` (`clax-commands` checks packs through it, for `clax pack check`, and a native `clax-server` before it records a version that lists packs); `clax-pack-run` (a pack's library runtime: one call of a library in a sandbox, its host over the documents and the journal, and a pack's cases on a scratch store) (its `conformance/page/` fixture is a library's calls as the page must answer them: `tests/conformance.rs` holds each against this runtime, and the bridge's `web/bridge/test/pack-conformance.test.ts` runs it through the page's runtime, `web/bridge/src/pack/`, so the two cannot drift; a case's expected outcome comes from the Rust side, which prints what it got) sits over `clax-store`, `clax-pack`, `clax-bot-sandbox` and `clax-surface`, never a sandbox implementation, and the run loop and the commands may reach both pack crates; and `clax-bot-js` (the native sandbox, over
embedded QuickJS) on `clax-bot-sandbox` alone; `clax-bot` (ClaxBot's run loop: the
`clax` script API, prompts, the step state machine and its driver) sits
over `clax-store`, `clax-sample`, `clax-bot-sandbox` and `clax-surface`, `clax-http` over
it, and `clax-server` over `clax-bot-js` too, an optional dependency
behind its default `native-sandbox` feature (without it, as in the
crates.io package, scripts answer `unavailable`); the hosted Worker,
`crates/clax-worker`, is a workspace of its
own over the daemon crates. `clax-fleet` (Clax instances across
processes, the server of the Kubernetes deployment, `docs/kubernetes.md`)
sits beside `clax-cli`, over `clax-server` and `clax-embedded`. `scripts/check-crate-layers.py`, a quality
gate, holds the rule crate by crate (its `ALLOWED` map) and fails a
dependency out of order.

Two loops, both on the checkout's dev home (`scripts/dev-home.sh`). The
repository's main checkout uses `~/.clax-dev`, whose daemon listens on port
7481. Each linked git worktree uses a home of its own,
`~/.clax-dev-<worktree directory name>`, on the first port of 7482-7499 that
no other dev home records when the home is made, so one branch's migrations
never upgrade the database another branch's build opens. A home's
`config.toml` records its port (`[serve] port = …`), written by whichever of
`just watch` and `just dev` runs first; `CLAX_HOME` and `CLAX_DEV_PORT` name
another home or port. Your agents' home, `~/.clax`, their daemon on 7480,
and the `clax` they have installed are never touched.

**The daemon and the web UI: `just watch`.** An auto-reloading server at
http://localhost:7481, which can be left running. A Rust change rebuilds and
restarts the daemon; a web change rebuilds `web/dist` (reload the browser).
Extra arguments go to `serve` (`just watch --bind 0.0.0.0`). Ctrl-C stops
everything. `CLAX_DEV_PORT=<port> just watch` uses another port, and a
`CLAX_HOME` you set is used as the home. `just watch --shared` serves the
agents' home, `~/.clax`, on 7480 instead: stop their daemon first with
`clax stop`, and expect an agent to start its own daemon there while a Rust
change rebuilds. `just dev` with no harness, or with an option first
(`just dev --shared`), runs `just watch`. `just serve`, `just stop` and
`just doctor` run the checkout's build on the dev home and its port, and
`just clax <arguments>` runs any other `clax` command there (`just clax
remote list`). `just watch` needs `cargo-watch` (`cargo install cargo-watch`).

**An agent on your working tree: `just dev claude|codex|grok|antigravity|pi`.** It builds
`clax`, copies it into a temporary directory put first on `PATH` (removed
when the session ends), starts the dev home's daemon, and starts the harness
on that home. When the session ends it stops the home's daemon if that runs
the session's own build and no agent is connected to it, so the next
session's build serves the routes and the web UI; a daemon running another
build (`just watch`'s, or another `just dev` session's) is left running. A
home whose database the build cannot open (upgraded by a
build with other migrations) stops it before the harness, with the error and
what to do:

```
just dev claude
just dev codex
just dev grok
just dev antigravity
just dev pi
just dev claude --resume  # extra arguments go to the harness
```

- Claude Code loads `plugins/claude-code` straight from the checkout
  (`--plugin-dir`), and an installed `clax@clax` is disabled for that
  session.
- Pi loads `plugins/pi/src/clax.ts` and its skill from the checkout. It runs
  with `-ne` so an installed Clax package does not load twice, which turns
  off your other Pi extensions for that session too.
- Codex cannot load a plugin from a directory, so `just dev codex` runs your
  installed Clax plugin, with your own `~/.codex` as it is, on the fresh
  build and the dev home. To try plugin, skill or hook changes in Codex, run
  `just install`.
- Grok works like Codex: `just dev grok` runs your installed clax-grok
  plugin, with your own `~/.grok`, on the fresh build and the dev home. To
  try plugin, skill or hook changes in Grok, run `just install`.
- Antigravity works like Grok: `just dev antigravity` runs `agy` with your
  installed clax-antigravity plugin and your own `~/.gemini`, on the fresh
  build and the dev home, which the plugin's MCP server and hooks inherit
  from `agy`. A workspace plugin is not used, because its tools are missing
  on the first turn. To try plugin, skill or hook changes in Antigravity,
  run `just install`.

**A second person: `scripts/dev-second-person.sh <invite>`.** To try People
(`/settings/people`) and the other multi-person surfaces alone, run the dev daemon on
the LAN (`just watch --bind 0.0.0.0`), open People as the owner
(http://localhost:7481/settings/people), choose **Invite a person**, and pass the
command's invite URL to the script. It connects a scratch Clax home (never
`~/.clax` or the dev home) as that person's machine, prints the browser link
that makes a browser that person (open it at the LAN address: there the
pages themselves do not open, as an artifact's site, `<ID>.localhost`, is
this machine's), and registers one agent of theirs. `scripts/dev-second-person.sh --off <home>`
disconnects it and removes the home.

**Connecting to a dev clax.dev: `just remote-e2e`.** The end-to-end check of
reading another Clax (`demo/remote-e2e.ts`): it builds the web UI, the
Worker and the daemon, starts the Worker with `just clax-dev-local`'s
settings and a daemon on a scratch home under `target/remote-e2e/`, each on
a free port, and walks the path above with a scripted agent (`clax mcp`):
`connect_instance`, Connect from an owner browser session, the device
approval there, a `read` of a private page, a `watch`, and a comment there
reaching `clax feedback follow --once`. Each step prints a line; it exits 0
when all pass, and stops everything it started. A passing run removes its
run directory (`--keep` keeps it), a failing one keeps it with its logs, and
each run prunes all but the last two (`--no-build` reuses the last builds).

Edit the plugin, skill or hooks, then start a new `just dev` session to pick
them up. A dev-home daemon left by an earlier `just dev` that could not stop
it (one that was killed), whose temporary binary is gone, is stopped at the
next `just dev` or `just watch`, which says so; a `just watch` daemon is left
alone, and `~/.clax` and port 7480 are never touched. `just install` puts
the working tree in front of your everyday agents (their daemon restarts on
the new build at their next call), and `just uninstall` takes it away again.

- `just help` (or bare `just`) lists every recipe with a description.
- `just test-affected` (`scripts/affected-tests.sh`) runs the Bazel tests
  downstream of your changes, chosen by the build graph: the working
  tree's edits, staged or not, and new files, against `HEAD`. A base
  (`just test-affected main`) adds every commit since its merge-base; a
  range (`<sha>^..<sha>`) takes its commits alone, without the working
  tree. Each changed file is its own label, a
  changed BUILD file or a removed file selects its package, and the tests
  are those that depend on them, less the `manual` ones. A change to the
  build itself (`MODULE.bazel`, its lockfile and the files it names,
  `.bazelrc`, a `.bzl` file, `bazel/`, `Cargo.lock`) runs every test. It
  names the files no target uses, which select nothing; `--list` prints
  the tests without running them, and other arguments go to `bazel test`.
- `just check` formats the Rust code, then runs every quality gate.
- `just ci` runs the same gates CI runs, without formatting.
- `just perf` runs the perf benchmarks. Performance is measured on demand
  and gates nothing: no check runs them, and they report a measure over its
  budget without failing.
- `just smoke-bot-surfaces` (`scripts/smoke-bot-surfaces.sh`, about a
  minute, gating nothing) runs the ClaxBot surfaces protocol between a
  real `clax serve` and `fake_host` processes, across a restart of the
  daemon: run it after changing the protocol's routes, its hub or
  `fake_host`.

Tests wait on conditions, never on time: no sleep stands in for a
condition, no wall-clock budget decides a result, and timed rules run on
an injected clock (a hang guard such as `clax_testkit::HANG`, `HANG_MS`,
`WAIT_MS` or Dart's `stuckAfter` only ends a test that is stuck). The
languages' linters hold the rule in test code (product code keeps real
time where it is the contract, and is never flagged), each with its own
narrow exemption, which names why real time is the contract at that one
site:

- Rust: clippy's `disallowed-methods` in `clippy.toml` refuse real time
  (sleeps, intervals, timeouts, `Instant::now`, `SystemTime::now`,
  chrono's `now`, `recv_timeout`) in test code: a test bounds a wait with
  `clax_testkit::{within, recv_within, until}` and moves time with
  tokio's paused clock or a manual clock the code under test already
  takes (`ManualSleeper`, `ManualClock`).
  `--config=clippy` (and the native runs) allow the lint on the command
  line, so product code is never flagged; test code turns it back on
  with `#[warn(clippy::disallowed_methods)]` on each `#[cfg(test)]`
  module and function and `#![warn(clippy::disallowed_methods)]` at each
  test crate root (`tests/`, `benches/`, clax-testkit, clax-fake-exe),
  which `//scripts:rust_test_timing` checks, and `-D warnings` makes a
  finding an error. Exemption:
  `#[expect(clippy::disallowed_methods, reason = "…")]` on the one
  function (the HANG helpers, a test-support wait on a real process); in
  clax-commands, linted again alone with a clippy.toml of its own (its
  disallowed methods turned back on everywhere, without the timing
  rules), an `#[allow]`.
- TypeScript and JavaScript: oxlint, with the in-repo plugin
  `web/lint/timing.mjs` (`clax-timing/*`) and the built-in
  `no-restricted-properties` for `waitForTimeout`, configured for test
  files only in `web/lint/timing.json` and run by `//web:lint` over web's,
  Pi's, the home app's and the Worker's tests: timers with a delay outside
  fake timers, literal timeouts that are no named hang guard (`timeout: 0`
  is one), clock differences that decide something, disabled tests and
  counted turns. Exemption: `// oxlint-disable-next-line
  clax-timing/<rule> -- <why>`.
- Dart: `//apps/clax_app/timing_lint:test_timing` reads the app's
  `test/` and `integration_test/` with package:analyzer's parser (an
  analyzer plugin would need pub at analysis time, which Bazel's sandbox
  does not give): `sleep`, real `Future.delayed` and `pump(d)` (inside
  `runAsync`, or anywhere in `integration_test/`), `DateTime.now()` and
  `Stopwatch` outside a `Clock`, literal timeouts below `stuckAfter`, and
  counted loops of event-loop turns. Exemption: `// ignore:
  timing_<rule> -- <why>` on the line or the line before.
- Shell: no linter reads it, so `scripts/check-test-timing.sh`
  (`//scripts:test_timing`) refuses a foreground `sleep <delay>`,
  Python's `time.sleep(`, and a comparison that judges a clock reading
  (`time.time()`, `time.monotonic()`, `Date.now()`, `date +%s`,
  `$SECONDS`, or a name computed from one: a budget, or a deadline ending
  a wait) in the scripts every sh_test in `scripts/BUILD.bazel` runs and
  in `scripts/test-*.sh`, `scripts/*.test.sh`, `scripts/fake-*`,
  `scripts/smoke-*.sh` and `scripts/*-smoke.sh`, with the Python and Node
  they embed (not the perf benchmarks, which measure and gate nothing); a
  test uses `scripts/lib/wait.sh`'s `wait_for` (in Python, a poll bounded
  by a count), asserts the outcome rather than its duration, and a hang
  is a process that never ends by itself (`exec sleep`, `sleep N &`),
  killed by its PID. Exemption: `# timing: <why>`.

An exemption without a reason, or one with nothing left to exempt, is a
finding too (but oxlint's timing run, and clax-commands' `#[allow]`s,
cannot tell a stale one). Every rule is binding: a finding fails the
ordinary gate (`--config=clippy`, `//web:lint`,
`//apps/clax_app/timing_lint:test_timing`, `//scripts:test_timing`).

Each crate's integration tests are one test binary, `tests/integration.rs`, with
a module per file in `tests/`; the few that must not share a process with
the rest have a second binary (`clax-cli/tests/descriptors.rs`). On macOS every new test
binary is assessed on its first run, after each rebuild. A new file in `tests/`
runs once a binary's root declares it (`mod name;`); a test checks that each
one is. To run
one file's tests: `cargo nextest run -p clax-server -E 'test(/^api_batch::/)'`,
or `cargo test -p clax-server --test integration api_batch::`.

`scripts/quality_gates.sh` runs every check CI runs: the justfile, plugin wrapper (`scripts/test-ensure-clax.sh`, `just wrapper-test`), release script, release command, SDK release command, release installer and dev script tests (`scripts/test-release.sh`, `scripts/test-release-script.sh` (`scripts/release.sh` against fakes of `gh`, `just` and Bazel), `scripts/test-release-sdk.sh` (`scripts/release-sdk.sh` against fakes of `gh`, `npm` and `pnpm`), `scripts/test-install.sh` (`just install-test`), `scripts/test-dev.sh`), the Clax app's build script test (`scripts/test-build-app-clax.sh`, a dry run with no build), and plugin structure tests (`scripts/test-plugins.sh`, which also checks, through `scripts/sync-plugins.py --check`, that the five skills, each plugin's copy of the wrapper and the tool hook, and the skill sections of `docs/contract.md` are what that script generates from `plugins/shared/skill/` and `scripts/` (edit there, then run it), that the plugins wire their Stop and prompt hooks, that the workspace, the plugin manifests, the Pi package and the plugins' wrapper's `CLAX_VERSION` carry one version (`scripts/check-version.sh`), that the plugins pin the newest `v*` release tag, that the Rust and Pi tool descriptions match `plugins/pi/test/fixtures/contract.json`, and that the tool lists in `docs/contract.md` and the READMEs name exactly that fixture's tools), the web lint (`oxlint`, configured in `web/.oxlintrc.json`), web typecheck and unit tests, the web build (before the Rust tests and the release build, which serve or embed it), `cargo fmt`, clippy with `-D warnings` over every target, the Rust tests (`cargo nextest`, or `cargo test` with a warning where nextest is not installed: `cargo install --locked cargo-nextest`), the comment-loop smoke (`scripts/smoke-comment-loop.sh`: a scripted Claude Code session, no model, through tiers 1, 2, 4 and 5 with a fake `codex`), the Pi extension's typecheck and tests, the Worker's checks (`crates/clax-worker`, whose format check, tests (the SQLite VFS's among them) and clippy are the workspace's: `scripts/worker-checks.sh`; `just worker-test` runs them all, under Bazel, `just worker-test-native` with Cargo and pnpm): `test-deploy-config.mjs`, then `test-wasm.mjs`, which builds the wasm Worker into `target/clax-worker/build`, writes through it under `wrangler dev --local` on free ports with fresh state under `target/clax-worker/wasm-test/`, restarts wrangler and checks the data and `PRAGMA integrity_check`, then `test-sandbox.mjs`, ClaxBot's sandbox conformance suite against the Worker Loader sandbox on that build (`crates/clax-worker/src/sandbox/`); and, after the web e2e tests, `e2e.mjs`, which runs the Clax server in its Durable Object under `wrangler dev --local` with the web UI from `web/dist` and checks in two browsers that a published artifact shows in the gallery and opens, that a comment reaches the other browser live over the stream's WebSocket, also after the server is rebuilt as after hibernation, and that everything is there after a restart), the Clax app's gate (`apps/clax_app/tool/check.sh`, skipped where `flutter` is not installed; see "The Clax app" below), and the Playwright end-to-end tests of the web UI. `just web-test` runs the web lint, typecheck, and unit tests.

The web UI is built first (`scripts/build-web.sh`, which keeps the modification times of output it did not change, so an unchanged web UI does not rebuild the release binary that embeds it) and its unit tests run next, alone, since some are timing-sensitive. The other gates then run in concurrent lanes (web e2e then the Worker's e2e, the Rust tests, clippy and `cargo fmt`, web lint and typecheck, the release build, Pi, the scripts, the Worker, the wasm32 check, the Clax app), the longest first, each printing a line as it finishes; a failed gate prints its output. The Rust tests are built before clippy runs, so they start as soon as they can. `pnpm install --frozen-lockfile` runs in `web/`, `plugins/pi/` and `crates/clax-worker/` only when `node_modules` was not installed from the current `pnpm-lock.yaml` by the same Node and pnpm (a hash in `node_modules/.clax-install-stamp`; `CLAX_PNPM_INSTALL=always` ignores it). One debug `clax` is built for the whole run and given to the tests that cannot name it and to the browser tests' daemons as `CLAX_TEST_BIN` (`just test` does the same for the Rust tests), and one release `clax` to the perf gates as `CLAX_PERF_BIN`. The perf gates then run alone, one at a time. The run ends with each gate's time and the total; a slow gate is reported, never failed. On a warm build cache and an otherwise idle machine, the whole run takes under two minutes.

The perf benchmarks, run on demand by `just perf` and by no check: each prints its measures beside its budgets, scaled by the run's own idle latency, and reports a measure over budget without failing:

- daemon latency (`scripts/perf-daemon.sh`): a release `clax` on a scratch home seeded with 300 artifacts, 2,400 threads and 7,200 comments by one viewer; while a gallery tab refreshes, ten galleries load, 12 MB `docs:batch` writes, long polls and event streams, and 16 MB publishes run in turn, `/healthz`, `/a/<id>`, `/c/<id>/v/1/` and `/api/artifacts/<id>` must keep a p95 of 50 ms and a max of 250 ms, and the gallery's list and attention requests alone, each timed against a fixed SQLite calibration read that the daemon runs on its own store workers, interleaved with it, must stay within about 1.4 times their measured ratios to it, so either query getting twice as slow fails on a fast machine, a slow one or a loaded one; medians over three rounds of 3 s windows per load (0.5 s in the quick mode), limits scaled by the run's own idle latency, and under the ten galleries to at least twice the galleries' own mean request latency; with two people connected by `clax connect` (6,000 comments by four authors, 50 approvals each), a person's agent's threads read and feedback poll (half the rows withheld) within 2 ms and 1 ms of the single-owner baseline that `scripts/perf-vis-baseline.sh <commit>` measures, the gateway's median signature verification within 150 µs, and a signed client polling beside every load; budgets in `scripts/perf-daemon-budget.json`;
- realtime clients (`scripts/perf-clients.sh`): 1,000 `/api/stream` clients on one release daemon, judged on delivery latency, cheap requests under load, memory per client, idle CPU and a client that never reads; a 16 s idle and a 15 s load window (3 s and 9 s in the quick mode: the load makes at least 40 writes, so one write held up by its commit cannot set the delivery p95 alone), budgets in `scripts/perf-clients-budget.json`;
- time to usable (`cd web && pnpm run perf`): link to first paint and to comment mode in a fresh tab, and link to the shell's first `ready` to the Clax app's host (`/a/<id>?app=1`, the end of the app's say → usable time), per frame mode, against `web/perf/budget.json`; the quick mode (`CLAX_PERF_QUICK=1`) takes 5 samples per mode instead of 9.

The numbers are kept in a perf log, one JSON line per run: the commit and
date, the runner, its CPU count and load average, and every measure (the
benchmarks above and the bundle bytes) beside its budget. Each benchmark
writes its measures to `CLAX_PERF_JSON` when it is set, and
`scripts/perf-log.sh record` makes the line. `just perf` prints it and
appends it to `target/perf-log.jsonl`, and never pushes. CI's `perf-log`
job runs the benchmarks after every green push to main, and its
`perf-log-publish` job appends the line to `perf/log.jsonl` on the orphan
branch `perf-log`; a number never fails either. `scripts/perf-log.sh show` fetches that branch and prints each
measure's trend over the last runs (`--runs N`, default 10; `--file
target/perf-log.jsonl` for the local log), marking a value over its
budget.

`clax-core`, `clax-rt`, `clax-mcp`, `clax-server` and `clax-content-git`
also build for `wasm32-unknown-unknown`, the target a Worker runs Rust as. `just
check-wasm` (`scripts/check-wasm.sh`) checks them there and fails on any
warning; arguments, when given, go to `cargo check` in place of that crate
list. The target alone decides what is built (`cfg(target_arch =
"wasm32")`, no cargo feature); `clax-server`'s crate documentation says
what the daemon alone runs and how the server reaches its runtime through
`clax-rt`. Bundled SQLite
for that target is C built by a clang with a wasm32 backend, which Apple's
clang lacks: the script takes `$LLVM_BIN`, else Homebrew's LLVM (`brew
install llvm`), else the `clang` on `PATH`, else the newest Debian or
Ubuntu `/usr/lib/llvm-<N>`, and fails saying what is missing (that LLVM, or
the target: `rustup target add wasm32-unknown-unknown`). `.cargo/config.toml` sets the
`getrandom_backend="wasm_js"` cfg for the target. On it the store runs in
single-connection mode (`Store::open_on`), and what needs a local machine is
built on unix only: the tool-call journal's real file system
(`toolpath::segment::StdFs`), git discovery (`gitctx::find_git` finds none),
`file://` links in exports, and file modes on the home's directories and
private files. The gates run this check in a lane of their own (`wasm32`),
so a machine running them needs that LLVM and the target.

One run of the gates at a time per checkout: a run holds a flock(2) on
`quality-gates.flock` in the checkout's git directory, a second run in the
same checkout waits for it, and the lock goes with its run however that run
ends, a kill -9 included. Separate worktrees still run in parallel.

`scripts/verify-harnesses.sh` (manual) checks `clax init` and `clax uninit`
against the real `claude`, `codex` and `pi` CLIs, entirely inside a scratch
root it deletes on exit, and prints a PASS/FAIL table. It tests `CLAX_BIN`,
or a fresh `cargo build`, never your installed `clax`; it refuses to run when
a scratch directory would fall inside your home, never reads or copies an
auth file, and runs Clax on a scratch port. The Pi session check, which needs
a model, runs only with `VERIFY_PI_SESSION=1` and a provider key you export.

### The SDK package

The reporter client, the embeddable overlay and the service client are
also built as an npm package, `@empathic/clax-client-sdk`, into
`web/dist-sdk` (`web/scripts/build-sdk.mjs`): ES modules with Svelte and
the overlay's other dependencies bundled, and declarations under
`types/`. It has three entries: `@empathic/clax-client-sdk`
(`ReporterClient`, `ClaxError` and the queue routes' types),
`@empathic/clax-client-sdk/overlay` (`overlay`, the same overlay as
`/_clax/overlay.js`) and `@empathic/clax-client-sdk/service`
(`ServiceClient` and `ClaxError`, for a backend only, also built as one
CommonJS file, `service.cjs`, under a `require` condition, with `.d.cts`
declarations). Its license is LGPL-2.1-only, that of `web/sdk`,
`web/overlay` and `web/bridge`.

- `just web` builds it beside the web build (`//web:dist_sdk` under Bazel,
  copied into `web/dist-sdk`); `pnpm run build:sdk` in `web/` builds it
  alone. `pnpm run build`, the web UI the binary embeds, does not build it,
  so a failure of the package's build fails no build of `clax`.
- `node scripts/build-sdk.mjs --watch`, in `web/`, rebuilds it on every
  change to its sources. `just watch` runs it natively; with Bazel it does
  not, so run `just web` again after a change (or the watch command, with
  `web/node_modules` installed).
- `//web:sdk_package` (`pnpm run test:sdk` after a build) checks the
  package as an app gets it, and `//web:bundle_size` holds its overlay
  entry to the `sdkOverlay` ceiling.
- Its manifest is `web/sdk/package.json`: its name, its version (its own,
  not Clax's) and the rest of its metadata. The build publishes it
  without `private` (which keeps `npm publish` from shipping the source
  directory) and adds `sideEffects`, `exports`, `types` and
  `typesVersions`; it refuses a manifest that sets any field but its
  metadata (`MANIFEST_FIELDS` in `web/scripts/build-sdk.mjs`), so no
  dependency (the package bundles its own), script or executable is
  published unseen. The file is also the nearest `package.json` of
  `web/sdk/src` in Clax's own builds, so it sets nothing that changes how
  they bundle. `just release-sdk` publishes it ("Releasing the SDK
  package" below).

To use the checkout's build from another app while developing, link the
directory, which keeps the package's own name:

```
"@empathic/clax-client-sdk": "link:/path/to/clax/web/dist-sdk"
```

in that app's `package.json` `dependencies` (pnpm and bun both read
`link:`), then install. A link is a symlink to the directory, so a rebuild
reaches the app without reinstalling; reload it, or restart its dev server
if that server cached the package.

### The Clax app

`apps/clax_app` is a Flutter app for Android, macOS, iPhone and iPad. It
runs Clax's core, the store and router `clax serve` runs, as a library
inside its own process (`crates/clax-embed`, behind four C functions the
app calls by FFI), with a home of its own under the app's support
directory (`clax-home/`): nothing listens on a port and no other program
runs. It shows each app full screen in a WebView that loads from a scheme
the app answers, and runs its own agent: the Claude API with your key,
or, in a desktop debug build, Claude Code. What it relies on from the
core and the shell is in `docs/contract.md` ("The Clax app's
agent", "The Clax app", "Sharing apps", "Device capabilities in the Clax
app", "Reading another app's documents", "Fetching from the network",
"Security model").

**Toolchains.** With Bazel (as for the rest of Clax) nothing needs
installing but Bazelisk and, for macOS, Xcode: Bazel fetches Flutter
3.47.7 and every pub package of `pubspec.lock`, the Android SDK (build
tools 36.0.0, platform 36, platform tools), NDK r28c, a JDK, the Maven
libraries the plugins need and the Rust targets, each by checksum, into
the cache every worktree shares. `docs/bazel.md`, "The Clax app", says
what builds what and how to upgrade each piece. The one input from this
machine is the Android debug key, `~/.android/debug.keystore`, which signs
the APK so it installs over one already on a phone.

The `-native` twins use Flutter, Gradle and Xcode as installed: Flutter
(stable; 3.47 is what it is built with), Xcode for macOS, and for Android a
JDK 17, the Android SDK (platform 36, build tools, platform tools,
command-line tools) and NDK 28.2.13676358. Point Flutter at them once, and
accept the SDK licences:

```
flutter config --jdk-dir "$(ls -d ~/Library/Java/jdk-17*/Contents/Home | head -1)"
flutter config --android-sdk ~/Library/Android/sdk
flutter doctor --android-licenses
flutter doctor
```

`scripts/build-app-clax.sh` (the native build of the embedded core)
takes the NDK from `ANDROID_NDK_HOME`, else
`~/Library/Android/sdk/ndk/28.2.13676358`, and adds the Rust targets
`aarch64-linux-android` and `x86_64-linux-android` itself.

**Recipes.** Each runs Bazel when it is installed and has a `-native` twin
(`just app-test-native`, `just app-apk-native`, …) that runs the native
tools as before; `scripts/run.sh --dry-run <recipe>` says what one would
run.

- `just app-test` runs the app's checks: `dart analyze` over the app's
  Dart (`//apps/clax_app:dart_analyze`, by
  `apps/clax_app/analysis_options.yaml`), each test file of `test/` as its
  own target (`//apps/clax_app:<dir>_<file>`; the `*_real_test.dart` files
  against the host's build of the embedded core), the prompt copies
  (`//apps/clax_app:prompt_sync`, `scripts/sync-app-prompt.sh --check`,
  which checks that the prompt assets in `apps/clax_app/assets/prompt`
  still copy `docs/contract.md`'s "Page contract" and "Runtime
  capabilities" sections and the served type definitions), the APK's and
  the macOS app's contents (`:apk_test`, `:macos_app_test`) and the
  version's (`:version_sync`). All of them are in `just ci`. After changing
  either contract section, run `scripts/sync-app-prompt.sh` and commit the
  assets with it. `just app-test-native` runs `apps/clax_app/tool/check.sh`
  (`flutter analyze`, `flutter test`, and the prompt check); its
  `*_real_test.dart` files run only when `CLAX_EMBED_LIB` names a host
  build of the core, and skip otherwise.
- `just app-integration` runs the integration tests on macOS, one app per
  file of `integration_test/` (`//apps/clax_app:integration_<name>`): the
  full loop (a scripted agent making and changing an app on the embedded
  core and inspector), app bundles end to end, the scheme's origins
  (`scheme_spike_test.dart`), and the Mac's window chrome (`mac_chrome_test.dart`: the toolbar, menus,
  Settings and Inbox windows, alert and sheets captured in light and dark,
  its menu text against `integration_test/goldens/main_menu.txt`, and
  clicks, drags and keys sent as AppKit events). Each opens the app's
  window and takes up to a few minutes, so they are not in `just ci`; run
  it in the background. The chrome test writes its PNGs to
  `$CLAX_MAC_SHOTS_DIR` (`--test_env=CLAX_MAC_SHOTS_DIR=$PWD/target/flutter-app/mac`)
  or the test's outputs. It needs no Screen Recording permission: it reads
  only Clax's own windows. On an unlocked, awake display with Clax able to
  come to the front, its captures come from the screen and its keys and
  clicks go through AppKit's event queue, and every check runs; on a locked
  or sleeping display (an agent's session) the windows are drawn from their
  layers instead (no materials or Liquid Glass, menus blank), events go to
  the views directly, and the key checks are skipped, as its log says. `just app-integration-native`
  runs `flutter test <file> -d macos` for each file, into
  `apps/clax_app/build/macos`.
- `just app-integration --ios` runs the simulator ones instead, the files
  `integration_test/ios_*_test.dart` (`//apps/clax_app:integration_ios_<name>`):
  a cold start with the core in the app's process, a cycle through the
  background, a make paused when the background time is spent, and a
  `.clax` opened in the app. Each installs its own debug app fresh on "Clax
  iPhone" (`just app-ios` creates it), booting it when it is not running
  and shutting it down after; `apps/clax_app/tool/ios-integration-run.sh`
  takes the screenshots a test asks for into the test's outputs
  (`bazel-testlogs/apps/clax_app/integration_ios_<name>/test.outputs/`).
  Bazel only.
- `just app-eval [--model ID] [--prompts a,b] [--max-spend USD] [--run
  NAME]` is the live build eval, run by hand and never by a gate: each
  prompt of `apps/clax_app/tool/eval/prompts.json` is built by the app's
  own agent on the Messages API, on a scratch home of the embedded core, to the end of
  its build. It needs `ANTHROPIC_API_KEY` and spends real money: up to $6 a
  build, refused before anything runs when that times the prompts is over
  `--max-spend` ($30 by default). Each run's files, screenshots, plan,
  per-run costs and a results table go to `target/flutter-app/eval/<run>/`.
  It builds the macOS debug app, so do not run it beside another macOS
  build or `just app-integration`.
- `just app-apk` builds the release APK, for arm64-v8a and x86_64 with the
  embedded core (`libclax_embed.so`) of each, and prints its path (`//apps/clax_app:apk`,
  `bazel-bin/apps/clax_app/apk.apk`). It is signed with the debug key,
  which is enough to install it on your own phone.
  `just app-apk-native` builds the core for Android with Cargo into
  `jniLibs/` and the APK with Gradle, at
  `apps/clax_app/build/app/outputs/flutter-apk/app-release.apk`.
- `just app-phone` builds HEAD's APK and installs it on the plugged-in
  phone (`scripts/app-phone.sh`, a dry run without
  `--i-know-what-i-am-doing`), with the SDK's `adb` Bazel fetches; a
  checkout with changes is built from a clean copy of HEAD. It then opens
  the app and waits, up to `APP_PHONE_READY_WAIT` seconds (300; a first
  launch after an upgrade may migrate and back up the store first), for
  the core's `clax-core: ready pid=<PID>` line in `adb logcat --pid` (a
  release build is not debuggable, so its `core.json` cannot be read with
  `run-as`), and checks the app keeps that PID.
- `just app-macos` builds the release (sandboxed) app, `Clax.app`, and
  prints its path (`//apps/clax_app:macos_app`, a zip);
  `just app-macos-native` builds it with Xcode, at
  `apps/clax_app/build/macos/Build/Products/Release/Clax.app`.
- `scripts/build-app-clax.sh [android|macos|all] [--debug]` builds the
  embedded core natively, with Cargo, and places it where the native app
  builds pick it up: `apps/clax_app/build-native/macos/libclax_embed.dylib`
  (universal, arm64 and x86_64, joined with `lipo`, as Xcode builds a
  Release app; with `--debug` the host CPU only), and stripped
  `apps/clax_app/android/app/src/main/jniLibs/{arm64-v8a,x86_64}/libclax_embed.so`
  (all git-ignored); the `-native` recipes run it first. With Bazel the
  APK and the macOS app build it themselves
  (`//crates/clax-embed:clax_embed_android_arm64`,
  `:clax_embed_android_x86_64`, `:clax_embed_macos`). A release build (the
  default) embeds `web/dist`, so it builds the web UI first. Each library
  is renamed into place, never copied over one that may be in use.

No test and no gate calls a model: the agent is tested against a scripted
backend and a fake Messages API server. Runs against a live model are
manual. A debug build given `--dart-define=CLAX_SCRIPTED_AGENT=<file>`
answers with the scripted results in that file (a JSON array of edit
results, or `{"error": "<message>"}` items) instead of a model, which drives
the whole app without one.

**The kit.** The agent's `add_kit` copies `apps/clax_app/assets/kit/`
(see its `README.md`) into an app; `kitApi` in
`lib/agent/tools/kit_tool.dart` describes it to the model, in the tool's
result and in the system prompt. The map part (`map.js`) loads its tiles
through `net`; `web/e2e/map.spec.ts` drives it in the app's view against
tiles the test answers at the shell's `net:fetch` request, the consent
dialog included.

**The home app.** The home screen is an app of its own, built from
`apps/clax_app/home/` (`index.html`, `home.js`, `home.css`, its tests, and
`manifest.json` naming its title, capabilities, lineage, release key,
release series and the kit files it carries) into the bundle the app
ships, `assets/home/home.clax`, with its release record
`assets/home/release.json`. On the first run the app installs it and
records its ID in `home.json`; at each start it updates the installed home
app from a newer shipped release (silently, unless the person changed it:
then they choose Update or Keep mine, once per release). The `home`
capability it uses is "The home screen's capability" in
`docs/contract.md`; `assets/kit/fake-home.js` stands in for it in its
tests (`add_kit` part `home`).

The bundle is a build output: every build of the app packs it from the
sources (`//apps/clax_app:home_bundle`, an asset of the APK and the macOS
app; natively `scripts/build-home-bundle.sh`, which `app-apk`, `app-macos`
and `app-test` run first), so `just app-phone`, `just app-apk` and `just
app-macos` ship the current `home/` with nothing to pack or commit. Its
version is chosen by the build (`apps/clax_app/tool/home-version.sh`):
the same while `home/` and `assets/kit/` are unchanged, and higher than
any earlier build's on this machine when they changed, so a phone given a
new build updates its home app. The release is `<release>.<version>`, the
manifest's `release` naming the series; `version` there is the floor the
built versions start above.

The bundle is signed by the home app's own key, and every release must be
signed by the same one: an install treats a bundle under another key as a
different app. Its seed is kept outside the repository, owner-only, at
`~/.config/clax/home-bundle/key` on the owner's Mac (`CLAX_HOME_BUNDLE_KEY`
names another file), beside `releases`, the ledger of the versions given;
keep that directory backed up. The manifest's `key` is the key's public
half, and a build with another key stops. A machine without the key (CI,
or anyone else's) signs with the development key, `tool/home-dev.key`, on
the development lineage: its app installs that home app as a different
one, which a release never updates.

```
just home-bundle                 # builds the bundle alone and prints its path
./scripts/build-home-bundle.sh   # natively, a dry run: says the version it would give
```

`test/home/home_bundle_test.dart` checks that the built bundle verifies,
matches its release record and holds today's `home/` and kit files.

**On an Android phone.** Turn on developer options and USB debugging, plug
the phone in, and from the checkout run:

```
just app-phone   # builds HEAD's APK, installs it keeping the app's data, and checks its core opens and the app stays up
```

or by hand, with an `adb` on `PATH`:

```
adb devices    # lists the phone; accept the prompt on it if it says unauthorized
adb install -r "$(just app-apk | tail -n 1)"
```

`flutter run --release -d <device>` from `apps/clax_app` builds, installs
and starts it in one step, once `scripts/build-app-clax.sh android` has
placed the core. The app needs Android 10 (API 29) or later on an arm64 or x86_64
device. Open it, tap Settings on the launcher (a banner says so while no
key is set), and paste a Claude API key into "Claude API key"; it is kept in
the phone's Keystore-backed secure storage and sent only to the Claude API.
Pick a model there too (Sonnet 5.5 by default; Haiku 5.5 is faster,
Opus 5.5 stronger). Then New: say or type what
you want. The app's core, its documents and every version stay on the
phone; only the model call leaves it. The core listens on no port, so
other apps on the phone have nothing to reach (see "Security model" in
`docs/contract.md`).

**On a Mac, with Claude Code instead of a key.** A sandboxed app cannot
start `claude`, so the Claude Code backend is offered only in a debug
build, which runs without the App Sandbox:

```
just app-macos-dev   # builds the embedded core and the home bundle, then flutter run -d macos
```

`just app-macos-dev` keeps you in `flutter run`, so `r` hot-reloads and `R`
hot-restarts; run it again after changing Swift, the menus or
`apps/clax_app/home`.

In Settings choose "Claude Code on this Mac" (it uses your Claude Code
login; set "Claude Code path" when `claude` is not on `PATH` or in
`~/.local/bin`). Each change runs `claude -p` with tools off, at effort low,
with `--safe-mode`, so your CLAUDE.md, memory, skills, plugins, hooks and
MCP servers stay out of it. The release build (`just app-macos`) is
sandboxed and offers only the Claude API with a key, kept in the login
keychain.

**Signing the Mac app, so the keychain stops asking.** By default the
macOS app and its embedded core are signed ad hoc: each build is a new
signature, the keychain item trusts only the build that saved it, and
macOS asks "clax_app wants to use your confidential information stored in
'flutter_secure_storage_service'" after every rebuild (once a launch: the
app reads the key once a process). With a free Apple Development
certificate (Xcode → Settings → Accounts → add your Apple Account →
Manage Certificates → + Apple Development), sign with it instead:

```
security find-certificate -c "Apple Development" -p | openssl x509 -noout -subject   # OU= is your team ID
sed 's/XXXXXXXXXX/<team ID>/' apps/clax_app/macos/Signing.xcconfig.example > apps/clax_app/macos/Signing.xcconfig
just app-macos
```

`apps/clax_app/macos/Signing.xcconfig` is gitignored; without it builds
stay ad hoc. On the first launch of a signed build the keychain asks once
more, since the saved item still lists only the ad-hoc build: click Always
Allow (or save the key again in Settings). After that, rebuilds keep the
same signature and do not ask.

**Using the app.**

- **Home.** Your apps in a grid, each with the icon its agent designed;
  the inbox button with its unread count; Settings; and New. A long press
  on a tile offers Open, Inspect and, while its plan has features left,
  Resume build. The home screen is itself an app: comment on it (Settings
  › Home screen › Open) to change it, as any app, for example "sort my
  apps alphabetically"; it never lists itself. When it cannot show (it
  fails to load, or has not shown within 10 seconds of a load of its
  page: the first at a start, and the reload after each Undo or Reset),
  Clax's built-in home screen takes its place with "Your home screen
  couldn't load", **Undo last change** and **Reset** (Clax's own home
  screen again, as a new version, your data and threads kept). Undo
  makes the version before the latest current again, as a new version;
  each Undo in a row steps back one more (from versions 1, 2 and 3, Undo
  restores 2, and Undo again 1), even across a restart, until there is
  no earlier version. Any other change (a new version from a comment, a
  Reset or an update) starts it again from the latest. Undo restores the
  files only: the home app's capabilities stay as they are. Settings ›
  Home screen has Open, Undo last change, Reset to Clax's home screen,
  and Use the built-in home screen.
- **Making an app.** New, then say or type what you want. The build view
  shows the plan as a live checklist, what the agent is doing, and a live
  preview of the page as it is written and rendered. Add, edit, drop or
  reorder features while it builds. Open app is offered as soon as the
  first version lands; the agent goes on building the rest of the plan,
  a version at a time, until it is done, the build has spent $6, or you
  Stop it (Resume carries on). Back to apps (Android's back, or Esc and
  ⌘[ on macOS) leaves a make running: up to three run at once, each a
  tile with its progress until it lands, and a tap shows its build view
  again. While a make or a change runs with Clax in the background,
  Android keeps a progress notification up, then posts "<title> is ready"
  (or that it changed, or couldn't); its tap opens the app.
- **When Claude can't be reached.** Comments and new apps are kept on the
  device at once, whether or not the Claude API can be reached. A make, a
  change, Keep going or Retry that cannot reach it waits instead of
  failing: the make's tile reads "Can't reach Claude" and its build view
  "Waiting for Claude", and a change says "Waiting for Claude" on the
  Clax pill over the app (in a pane, its top app bar) and on its thread,
  which offers Try now and Cancel (Cancel stops that comment alone; the
  thread then reads Cancelled, with Send again). While something waits and
  Clax is in front, it probes the API, every few seconds at first and less
  often the longer it stays down, and at once when Clax comes back to the
  front or you tap Try now; the work goes on by itself when it answers,
  also after Clax restarts. A run that loses the connection part way
  pauses and resumes from the turn it was on, without repeating what it
  already did; waiting does not count against its time limit. A turn
  whose connection breaks more than five times waits for Try now or for
  Clax to come back to the front, and each broken attempt that reached the
  API counts toward the run's turn and cost limits.
- **Commenting.** Nothing of Clax's is drawn over an open app. On Android,
  a silent notification named after the app stays up while it is open,
  with **Comment** and **Threads**; on macOS, View › Comment (⇧⌘K) and View ›
  Show Threads (⌘K). A two-finger swipe left opens the threads too, and when
  notifications are off, or you swiped the notice away, a thin handle on
  the right edge does. Comment mode frames the page and puts a bar under it: "Tap anything to comment
  on it", **Comment on the whole app** (a comment on no element), Threads
  (with the open count), Voice (whether a pick starts dictation) and ✕.
  Tap what you want changed to comment there; hold, then drag, to select
  text or draw an area. Clax's composer docks at the bottom (over the
  page, which keeps its size, and above the keyboard) and shows what the
  comment is on: the screenshot of what you picked beside its words, the
  selected text, or a "Whole app" chip. Dictate or type, then Send (or
  Cancel, or Add to plan while the app builds); the threads show each
  comment's screenshot too. The page stays
  usable while the change runs: the Working chip narrates it and folds
  into a small pill at the top right, just under the status bar and any
  camera cutout, and a tap opens the change in progress (its
  comments, steps and latest render, Stop, and Open thread).
- **New versions.** A new version of the open app (a change, a build's
  next feature, an update) never replaces it by itself: a toast "New
  version ready" offers **Reload**, which swaps it in place on the page
  and route you are on, with your data and scroll kept. While you are
  writing a comment the toast waits until you send or cancel it; if it
  fades, it comes back the next time you return to the app. A new app you
  just made opens on its first version directly. A toast says when Clax replied, and
  View opens the thread at its reply; a thread's page takes replies, shows
  Retry on a failed change and opens the version that addressed it.
- **Big changes.** A change has one run of 10 steps, 3 checks and 2
  minutes. A request too big for that (a new screen, several features)
  becomes a short build plan instead: the reply says so and the Working
  chip shows the build, as for a new app. A change that still runs out
  says which limit it hit ("too big for one go — it needed more than 10
  steps"), how often it stopped and what it cost, the files its draft
  changed so far and the agent's latest notes, and offers **Keep going**:
  it goes on from the stopped run's unfinished draft, notes and answers,
  kept until the app changes under that draft. When the draft cannot be
  used, Keep going starts again from the current app and its reply says
  so. After a second stop, Keep going plans the rest as a build instead.
  A change and its Keep goings may cost $6 together. A build
  that spent its $6 waits; Resume on it starts a new $6.
- **Questions.** When the agent asks you something while its app is on
  screen, the question docks in a sheet at the bottom, with a light tap
  (back or Esc closes it before anything else). Over another app a toast
  says so, and View shows it; on the home screen, the build view or the
  inbox it opens in a sheet; with Clax in the background a notification
  "<title> has a question" shows it when tapped. A second question waits
  for the first to close.
- **Inbox.** Replies, new versions, new apps, questions and finished work
  across your apps, newest first and live: Unread or All, filters by kind,
  search, Mark all read; a tap opens the thread, version, app or
  question.
- **Versions.** The threads panel's Versions tab lists every version:
  tap one to preview it, Restore (or Undo) to make an earlier one's files
  current again; the app's capabilities stay as they are. A version's
  page shows the threads it addressed and the files it changed, with a
  line diff against the version before, or against the current one with
  Compare with current.
- **Inspector.** Inspect on a tile's long press shows what an app is made
  of: Overview (title, ID, versions, size, capabilities, history), Files
  (read-only), Data (collections and documents as JSON), Permissions
  (reads of other apps, the agent's remembered read consents, device
  capabilities, network hosts and AI use, each revocable) and Plan.
- **Location.** The first time an app asks where you are, Clax offers
  Precise, Approximate (only your area, about 2 km across) or Don't allow,
  and keeps the answer until you revoke it in the inspector's Permissions.
  An app may follow your location only while it is on screen: a small
  location pill shows at the top left meanwhile, a tap on it stops it, and
  leaving the app stops it for good until the app asks again from a tap.
  On the Mac the window's toolbar also shows Location while an app follows
  you, and a click on it stops it the same way. When Android or macOS will
  not ask again, or the device's location is off, a toast offers Open
  settings.
- **Camera.** An app may take a photo when you let it: on the Mac Clax
  shows a sheet with the camera's live picture, Cancel and Take Photo.
- **Sharing an app.** Share app (Export… on the Mac) on a tile's long
  press or on the inspector's Overview makes the app a `.clax` file and
  hands it to the share sheet (on the Mac, a save panel). The sheet says
  which version goes and how many files; **Include my data** (off by
  default, and unavailable past 2,000 documents or 8 MiB) adds the app's
  documents, so the other person starts with them. Never in the file: your
  API key, your other apps or their data, comment threads, earlier
  versions, or the permissions you granted. The first share of an app
  makes your sharing key and calls it v1; sharing again after a change
  makes the next version, and sharing an unchanged app again sends the
  same version. Settings › Sharing holds **Your name**, shown to the
  people you share with, and, once you have shared, your sharing key's
  fingerprint (`7KQ2-M9XD-4FTA-QW3B`).
- **Installing one.** Open a `.clax` file in Clax: from Files or a
  message on Android (Open with, or Share to Clax), by double-clicking it
  in Finder on the Mac, or with Import app… in the launcher's overflow
  menu on either. The install sheet shows the app, who it is from (their
  name as they gave it, which anyone can claim, beside their key's
  fingerprint: check the fingerprint with them another way when it
  matters), what it can ask for (each capability in words, the internet
  hosts by name) and whether it comes with documents. Install, and the
  app opens. It needs no API key to install or use; changing it, or an
  app that uses Claude, does. A file that was damaged or changed after it
  was signed, or that is not a Clax app, is refused with one sentence.
- **Updates.** An update is a later file of the same app from the same
  sender; there are no automatic checks. Opening it offers Update (with
  what the new version also asks for), and the update is checked before it
  lands: Clax runs it against a copy of your data (its data upgrade, its
  page and its tests), and only when all pass does it become the app's
  next version, with your documents kept and the earlier versions still
  in Versions. When the check fails, "Your app is unchanged", and Details
  says why. While an update runs, the app shows "Updating…"; if its data
  upgrade then fails on your documents, the app goes back to the version
  before (files, title, icon and permissions) with your documents as they
  were, your own private ones included. An update cut short by Clax quitting is put back at the next
  start, or, when the app changed since, Clax asks whether to Restore or
  Discard. If you changed the app yourself, choose **Update (replaces
  your changes)** or **Keep mine (stop updates for this app)** (for the
  home app, **Keep mine (skip this update)**: the next release asks
  again). A file of
  an older or the same version is not installed; the same app signed by
  someone else's key, or the original of an app you made your own,
  installs as a separate app beside yours. Sharing an app you installed
  sends the sender's file as you received it; if you changed it, you may
  instead share **your version as a new app**, which you then update
  yourself.
- **Back.** In an app, back (Android's back gesture or button, Esc or ⌘[
  on macOS) first closes what is over the page (the questions sheet, the
  composer, the threads panel, the comment bar), then goes back through
  the app's own pages and routes, and only from where the app started
  returns to your apps. Elsewhere it goes back a screen. On macOS Esc in a
  text field only leaves the field, and while an app's page has the
  keyboard only ⌘[ goes back.

The app keeps its own records in its application support directory
(inside `~/Library/Containers/dev.empathic.clax` for the sandboxed macOS
build): `settings.json`, `timings.jsonl` (say → usable, long-press →
landed and home-usable times, also listed in Settings),
`agent-timings.jsonl`,
`lineages.json` (which apps were shared or installed as files, and under
which key), `home.json` (the home app's ID, whether the built-in home
screen is chosen, the shipped release the person kept their own home
app over, and where Undo last change has stepped back to),
`bundles/<ID>.clax` (each installed app's file as received, for sharing
it on), `snapshots/` (an app's documents while an update
upgrades them, put back if it fails or Clax ends part way), and
`clax-home/`, the core's home. The sharing key is in the platform's
secure storage beside the API key; uninstalling Clax loses it, and your
later files then install on others' devices as separate apps. It never touches `~/.clax` or port 7480.

A cold start shows the Clax mark while the core opens, then the home
app's page under its loading cover. An app's page, the home app's
included, is covered while it loads: the plain surface for 100 ms, then
the working Clax mark at the centre, which once shown stays for at least
one full breath (`AppCover` and `CoverTiming` in
`apps/clax_app/lib/ui/app_cover.dart`); under reduced motion the still
mark is not held. A new app handed over from its build view shows the
same cover.

**Measuring the home screen's start.** `home-usable` runs from the app's
launch (its `main`) to the home app's first `shown()`. Each launch adds
one line to `timings.jsonl`. On the phone:

```sh
just app-phone        # build and install the release APK
adb shell am force-stop dev.empathic.clax
adb shell am start -W -n dev.empathic.clax/dev.empathic.clax_app.MainActivity
```

Each `am start` after a `force-stop` is a cold start; Settings lists the
last ten timings ("Launch → home usable").

On macOS, `CLAX_APP_DIR=<dir inside the app's container>` in the
environment of the app's executable (`Clax.app/Contents/MacOS/Clax`)
gives it a scratch support and cache directory.

`scripts/perf-app-launch.sh` does those cold starts and reports the
median and p90 of `home-usable`; it gates nothing, and without
`--i-know-what-i-am-doing` it prints its steps and changes nothing:

```sh
scripts/perf-app-launch.sh --macos --i-know-what-i-am-doing    # builds the macOS app
scripts/perf-app-launch.sh --macos --app <Clax.app or its zip> --commit <sha> --runs 5 --i-know-what-i-am-doing
scripts/perf-app-launch.sh --android --commit <sha> --i-know-what-i-am-doing  # the app installed on the phone
```

On macOS it never runs the build as `dev.empathic.clax`: it makes a copy
of it once per build under `target/perf/clax-perf-<sha>`, sets the copy's
`CFBundleIdentifier` to `dev.empathic.clax.perf` and signs it again ad
hoc with its entitlements kept, so the copy runs in a sandbox container of
its own, `~/Library/Containers/dev.empathic.clax.perf`, which the script
removes before the first launch and at the end. Your installed app's
container is never read or written. The login keychain is not kept per
container, though, so each launch runs with `CLAX_APP_NO_KEY=1`: the app
then reads no saved API key and saves none (no keychain access at all, as
if none were saved), and its core opens with `sample()` off. Without
it the copy would ask for the key item your installed app keeps, and
macOS would ask you whether to let it, before the core opened. A build
from before the variable was honoured still asks. On Android the
installed app is measured, on its own home and with its own key (the
variable does not reach an Android app, and a Keystore read asks
nothing), and its timings are read from its log: the app says each
`timings.jsonl` line in logcat after `clax-timing: `, which the script
reads with `adb logcat -d --pid=<the launch's PID>`. A release build is not
debuggable, so `run-as` cannot read its files.

One launch more than `--runs` (default 9) is made and the first dropped.
The run stops before the first launch
while the Mac's screen is locked, and after a dropped launch that never
reaches its home screen. The JSON names the build measured (`--commit`,
the app, its digest and version). `just perf` runs the macOS measure
after the other benchmarks; with `CLAX_PERF_JSON` set the figures and
the missing launches go to the perf log (`scripts/perf-log.sh`), the p90
beside its budget in `web/perf/app-budget.json`
(`<platform>.app_home_usable_ms`), which
`--record` writes for a platform that has none, the p90 rounded up to
50 ms, and refuses to write from a run with any launch missing.

Taking the launch baseline, the daemon's numbers before the app runs on
the embedded core. An agent never makes a git worktree; you may.

1. Name the build. It must include the commit that made the app honour
   `CLAX_APP_NO_KEY` (else its launches wait on the keychain question
   above), and come from before the app was put on the core: the branch
   head while "Run the app on the embedded core" has not landed, else the
   commit before it. The last command checks the first condition.

   ```sh
   C=$(git rev-parse HEAD)
   # once "Run the app on the embedded core" has landed:
   C=$(git rev-parse "$(git log -1 --format=%H --grep='^Run the app on the embedded core')^")
   K=$(git log --reverse --format=%H -S CLAX_APP_NO_KEY -- apps/clax_app/lib/platform/secure_key.dart | head -1)
   git merge-base --is-ancestor "$K" "$C" && echo "$C honours CLAX_APP_NO_KEY"
   ```

2. Build its macOS app in a checkout of `$C` that you make, and keep its
   zip here (`just app-macos` prints the zip's path last):

   ```sh
   git worktree add ../clax-baseline "$C"
   (cd ../clax-baseline && just app-macos)
   mkdir -p target/perf && cp <the zip it printed> "target/perf/clax-macos-$C.zip"
   git worktree remove ../clax-baseline
   ```

3. With the screen unlocked, from this checkout (each launch reads no
   saved key, so nothing asks for the keychain):

   ```sh
   CLAX_PERF_JSON=target/perf/app-launch-before.json scripts/perf-app-launch.sh --macos \
       --app "target/perf/clax-macos-$C.zip" --commit "$C" --runs 9 --record --i-know-what-i-am-doing
   ```

4. Log it under the measured build:

   ```sh
   PERF_COMMIT="$C" scripts/perf-log.sh record --append target/perf-log.jsonl target/perf/app-launch-before.json
   ```

5. On the phone, on the build installed now (not `just app-phone`: a
   build of this branch is not installed on your devices before their
   homes are checked), unlocked and awake, with `P` the commit that build
   was made from. The script reads the launch timings from the app's log
   (`clax-timing:` lines), which only builds that include "Log the core's
   readiness and the launch timings to the platform log" write; a release
   build from before it writes none, and its files cannot be read with
   `run-as`, so on such a build every launch counts as missing:

   ```sh
   adb shell dumpsys package dev.empathic.clax | grep -m1 versionName
   CLAX_PERF_JSON=target/perf/app-launch-before-phone.json scripts/perf-app-launch.sh --android \
       --commit "$P" --record --i-know-what-i-am-doing
   PERF_COMMIT="$P" scripts/perf-log.sh record --append target/perf-log.jsonl target/perf/app-launch-before-phone.json
   ```

6. Commit `web/perf/app-budget.json`, with both runs' medians and p90s in
   the message.

### Clax on iPhone and iPad

On iPhone and iPad, as on Android and the Mac, the core runs inside the
app's own process, and iOS lets an app start no other program, so everything in Clax that
runs one is left out there. The core's code keeps each of those paths off
on iOS when it is compiled (`//scripts:ios_spawns` checks that no new one
appears unlisted).

What runs on iOS: the app's own agent over the Messages API with your
key, every artifact, version, thread and question route, `sample()`,
rooms, and app bundles (`.clax` files).

What does not:

- local agents (Claude Code, Codex, Pi) and their hooks: there is
  nothing to run them;
- Codex tier-5 push;
- "Claude Code on this Mac" as the app's agent;
- the `clax` CLI and plugin installs;
- parent-PID credential files;
- the repository context of sessions (no git runs, so a session's
  capture is `unavailable`);
- MCP over HTTP (`/mcp`): the core in the app listens on no port.

**On the iOS simulator.** With Xcode and its iOS simulator runtime
installed (`xcodebuild -downloadPlatform iOS`, about 8.5 GB), from the
checkout run:

```
just app-ios                      # "Clax iPhone"
APP_IOS_DEVICE=ipad just app-ios  # "Clax iPad"
scripts/app-ios.sh                # a dry run: prints each step's command
```

It builds the app for the simulator with Bazel (`//apps/clax_app:ios_app`
in debug, the only build the simulator runs; uncommitted changes
included), creates the simulator from the newest iOS runtime when it is
missing, boots it, installs the app keeping its data, launches it, and
waits for its core: a `core.json` in the app's data container
(`Library/Application Support`) naming the launched PID with the state
`ready` (one naming it `failed` ends the wait). It ends "Clax is up on
Clax iPhone" and leaves the simulator running; `scripts/app-ios.sh
--udid` prints its UDID (for `xcrun simctl io <udid> screenshot`). It
touches no other simulator.

#### Signing for a device and TestFlight

The simulator app is unsigned and needs none of this. A build for a
device (`//apps/clax_app:ipa_dev`) or for TestFlight
(`//apps/clax_app:ipa_appstore`) is signed with your Apple Developer
team's files, which stay on your Mac in one directory,
`~/.config/clax/apple/` (`CLAX_APPLE_DIR` names another). Bazel reads it
through `@clax_apple_signing` (`bazel/apple/signing.bzl`); the builds that
use it run on this Mac and are never cached, locally or remotely, so no
profile, key or signed app leaves it. Never commit these files.

Without them, the simulator builds as before, and a device or TestFlight
build stops before it starts, naming each file it lacks and this
directory. A device build needs `team-id` and
`clax-development.mobileprovision`; a TestFlight build needs `team-id`,
`clax-appstore.mobileprovision`, and the API key with its two IDs.

Make the directory owner-only, and keep every file in it so:

```
mkdir -m 700 ~/.config/clax/apple
chmod 600 ~/.config/clax/apple/*
```

A directory or file the group or others can read is refused, with its
path and mode. Bazel sees a change to a file at once, but not a change to
the directory's own mode: after `chmod 700` on it, run
`bazelisk fetch --force --repo=@clax_apple_signing`.

| File | What it is | How to get it |
|---|---|---|
| `team-id` | your team's 10-character ID, on one line | developer.apple.com › Account › Membership details, "Team ID" |
| `clax-development.mobileprovision` | the development provisioning profile: the App ID, the Apple Development certificate and your devices | developer.apple.com › Certificates, Identifiers & Profiles › Profiles › +, "iOS App Development" |
| `clax-appstore.mobileprovision` | the App Store provisioning profile: the App ID and the Apple Distribution certificate | the same page, "App Store Connect" under Distribution |
| `AuthKey_<KEYID>.p8` | the App Store Connect API key the upload uses | App Store Connect › Users and Access › Integrations › App Store Connect API › Team Keys, +, with the Developer role. Apple lets you download it once |
| `api-key-id` | that key's Key ID (the `<KEYID>` of its file name), on one line | the key's row on the same page |
| `api-issuer-id` | your team's Issuer ID, on one line | above the keys on the same page |

Before the profiles:

1. **The certificates.** "Apple Development" and "Apple Distribution"
   live in your login keychain, not in this directory: `codesign` reads
   them there, and rules_apple picks the identity the profile names.
   Create each in Xcode › Settings › Accounts › Manage Certificates, or
   on developer.apple.com › Certificates with a request made by Keychain
   Access › Certificate Assistant.
2. **The App ID.** Under Identifiers, an explicit App ID for the bundle
   ID `dev.empathic.clax` (`IOS_BUNDLE_ID` in `bazel/flutter/ios.bzl`),
   with no extra capabilities: the app's entitlements ask for none but the
   keychain group every app has.
3. **The devices.** Under Devices, each iPhone and iPad by its UDID
   (`xcrun devicectl list devices` shows it for a connected or paired
   one). A device added later needs the development profile made again.
4. **The app record.** For TestFlight, an app in App Store Connect › Apps
   with that bundle ID.

Download each profile and save it under the name above. The entitlements
are made from `team-id`: `<team>.dev.empathic.clax` as the
`application-identifier` and the keychain group, the team, and
`get-task-allow` on the development build only.

To check the directory: `bazelisk test //bazel/apple:signing_test` builds
every input from it and fails naming whatever is missing or refused. To
build: `bazelisk build //apps/clax_app:ipa_dev -c opt
--ios_multi_cpus=arm64` (or `:ipa_appstore`).

**On a device, and to TestFlight.** From the checkout:

```
just app-iphone                   # build, install on the iPhone or iPad, launch
just app-iphone-testflight        # build and upload to TestFlight
scripts/app-iphone.sh             # a dry run: prints each step's command
scripts/app-iphone.sh --testflight
```

Both build HEAD exactly: with uncommitted changes they build a clean copy
of HEAD at `target/app-iphone/tree` (and say so). They stop before
building when a file of this directory is missing, naming each one.

`just app-iphone` builds the development-signed app (`:ipa_dev`, `-c opt
--ios_multi_cpus=arm64`, stripped), then installs it with `xcrun devicectl
device install app` on the connected or paired device, keeping the app's
data, launches it and reads `core.json` from its data container until it
names the launched PID ready. The device need not be connected until the build
is done (it then waits up to 15 minutes, `APP_IPHONE_WAIT` seconds); with
more than one, `APP_IPHONE_DEVICE` names the one to use (its name or
UDID). The device must be in the development profile, trust this Mac, and
have Developer Mode on (Settings › Privacy & Security).

`just app-iphone-testflight` (or `just app-iphone --testflight`) builds
the App Store-signed app (`:ipa_appstore`) with the next build number and
uploads it with `xcrun altool --upload-package` and the API key above,
then prints the build number and the App Store Connect link; the build
shows in TestFlight once App Store Connect has processed it. The build
numbers are this Mac's: `builds` in this directory holds one line per
marketing version (`pubspec.yaml`'s version name), `<version> <last
number>`. Each upload takes the next number and writes it there before
uploading, so no number is given twice, even after a failed upload;
nothing is committed. Keep the file with the rest of the directory: a
Mac without it starts each version at 1 again, which App Store Connect
refuses once that number is uploaded. When `altool` refuses an upload,
Transporter (the app) uploads the same `.ipa`, whose path it prints.

## Releasing

A release is what the plugins download, and what `install.sh` installs.
Only a person cuts one. Its downloads work only while the repository is
public.

Releases come from the `prod` branch, and so does clax.dev: production
deploys from GitHub Actions, never from a laptop (`docs/prod.md`). Every
change reaches `prod` as a release: a pull request from
`release/<version>` that raises the version. While it is open it is
staging; merging it releases it. The only local step is cutting it.

### The runbook

1. **Cut** the release pull request, from a checkout on `main` at
   `origin/main`'s commit (preflight refuses any other branch, a detached
   HEAD, and a `main` behind or ahead of origin's; a run that only says
   where a release is, its pull request open or merged, runs from
   anywhere):

   ```
   just release 0.6.0                              # a dry run: the checks, and every step with whether it is done
   just release 0.6.0 --i-know-what-i-am-doing     # the release branch and its pull request into prod
   ```

2. **Try staging.** On every push to `release/<version>`, `staging.yml`
   builds the release candidate once (the binaries with `SHA256SUMS`, and
   the Worker, each file attested), deploys that Worker as the pull
   request's own instance, `https://pr-<N>.clax-staging.dev`, configured
   as clax.dev is but starting empty, smokes it, and comments its address
   on the pull request (`docs/prod.md`, "Staging"). Sign in there with
   GitHub as the owner; the candidate's binaries are the run's
   `release-dist` artifact, for `CLAX_BIN`. A fix is a commit pushed to
   the release branch (signed, by an admin: the `release` ruleset), which
   builds and deploys staging again.

3. **Merge** the pull request once CI and staging pass, with a merge
   commit (Create a merge commit, not squash or rebase: the merge
   commit's second parent is the tested head). Deploy prod then waits for
   your approval of its `deploy` job (the `production` environment's
   required reviewer); approve it.

4. **Watch Deploy prod** finish (`gh run list --workflow deploy-prod.yml`,
   or the link `just release 0.6.0` prints once `prod` is at the
   version). It builds nothing that ships:
   - **candidate:** `scripts/find-candidate.sh` takes the merge commit's
     second parent, refuses a merge whose tree is not that head's
     (`prod` moved while the pull request was open: cut the release
     again), and finds the latest successful `staging.yml` run of the
     head; `scripts/verify-candidate.sh` checks every file of its
     artifacts with `gh attestation verify`, as made by `release.yml` or
     `staging.yml` at that commit, and refuses the whole candidate if one
     fails.
   - **deploy**, once approved: clax.dev from the candidate Worker
     (`--no-build`, which refuses a Worker built from another tree), then
     `/healthz`, a site host and the smoke. When clax.dev already runs
     the merge commit (a run again), nothing is uploaded
     (`--unless-live`): only the checks and the smoke run.
   - **publish:** the tag `v<version>` on the merge commit and the GitHub
     release, from the candidate's files, as a draft (a published release
     is immutable, so every asset is on it first).
   - **fleet:** `fleet-image.yml`, run on the tag and waited for (a tag
     made with a workflow's token starts no workflow): the `clax-fleet`
     image of the version, and `clax-fleet.yaml` on the draft.
   - **release:** publishes the draft, once it holds `clax-fleet.yaml`.
   - **carry:** as the release GitHub App, `scripts/carry-release.sh`
     merges `prod`'s merge commit into `main`'s tip (all that `prod` has
     and `main` lacks: the release branch's own commits, and those of an
     earlier release whose carry never reached `main`),
     pins the plugins to the new release (`scripts/pin-release.sh`),
     makes that one commit through GitHub's API (so GitHub signs it),
     opens the pull request `carry/<version>` into `main`, waits for CI's
     `bazel` job on it (`scripts/wait-ci.sh`) and squash merges it. The
     marketplaces see the version and its pin in one push, after the
     release they pin exists.
   - **pi:** once CI passes on that commit of `main`, Publish Pi package
     from it.
   - **teardown:** the reaper (`preview-reaper.yml`), run on `main`, which
     removes the staging instance of the now closed pull request.

5. **What is left by hand:** the crates.io package ("The crates.io
   package", below), and the SDK package when `main` carries a version npm
   lacks ("Releasing the SDK package").

Each Deploy prod job finds what an earlier run of it did, so a failed run
is rerun (`gh run rerun <ID> --failed`) once its cause is fixed: a Worker
already running the merge commit is not uploaded again (the instance is
not restarted; only Actions, Deploy prod, Run workflow on `prod` with
`redeploy` uploads it again), a release of the version made from the
merge commit's tree is kept (one from another tree fails the job), a run
of `fleet-image.yml` on the tag that passed or is running is this one, a
merged carry is found and an open one waited for and merged, and a Pi
version npm has is not published again. A carry that conflicts with
`main` (`main` changed a line the bump changes) fails, naming the files:
carry it by hand, as below. A release whose run never got as far as its
carry is carried by the next release's. A failed deploy rolls nothing
back (`docs/prod.md`, "Rollback").

The smoke's push step passes when the pushed commit becomes a version,
through Cloudflare's `pushed` event or, when none arrives within its wait,
through the publish after it (the instance records unrecorded commits
before every publish). An event that did not arrive is a warning on the
run, not a failure: Clax subscribes no repository to those events, so no
one's push depends on them (`crates/clax-worker/README.md`).

### What `just release` does

`just release` runs `scripts/release.sh` as it is (no build system in
between). With no version, it prints the current release, the versions
`origin/prod` and `origin/main` are at, any release pull request open
into `prod`, and the next patch, minor and major versions, and changes
nothing. Given a version, the steps run in order, each once the one before
it is done, and the dry run lists them, with Deploy prod's jobs after the
merge and which of them run at once. Until `origin/prod`'s version is the
release's, it prepares the pull request (steps 2-9), in a worktree of its
own, `target/release/worktree-<version>`, leaving the checkout it is run
from as it is (where `release/<version>` is checked out already, it works
there instead): it checks out `release/<version>`, cut from
`origin/prod` (or the branch as it stands, here or on origin); makes a
signed merge of `origin/main` into it, "Merge origin/main into
release/<version>" (`main` carries every earlier release's version and
pin, so the version files merge cleanly); runs `scripts/bump-version.sh`,
`just bazel-sync` until it changes nothing, and `scripts/check-version.sh`
(the version files agree); makes the signed commit "Release <version>";
pushes the branch, then removes the worktree and the local branch it
made; and opens its pull request into `prod` with `gh pr
create`, with the release's checklist, printing its URL. It runs no build
and no tests: CI runs every gate on the pull request, including the check
that it raises the version and that its head is a `release/X.Y.Z` branch
of this repository. Then it stops (step 10, the merge, is yours). A run
while the pull request is open prints its URL again and changes nothing;
one once `origin/prod` is at the version prints the Deploy prod run of
`prod`'s tip and changes nothing. The bump lives on the release branch,
never on `main`, until its release exists: harnesses update a plugin when
its version changes, so `main` must get the version and the pin to its
release in one push.

The dry run changes nothing (it fetches `main` and `prod` from origin, and
the release branch when origin has it, which moves only the
remote-tracking refs). It checks first, and so does every run, which
refuses to start unless: the version is `X.Y.Z` and newer than every `v*`
tag here and on origin, with no tag of it yet; `origin/prod` is older
than it; the checkout is clean (no untracked file); the release branch
holds `origin/prod`'s tip and adds only merges of `origin/main` and the
release commit. It also needs `gh` signed in (`gh auth status`); commit
signing working (a signed commit written to a scratch object directory);
and `just`, Bazelisk or Bazel, `python3` and `curl` on `PATH`. It signs
every commit with your signing key, never force-pushes, and checks that
each commit it pushes carries a signature. Before the first step it lists
every step, done or to do, with an estimate of the time in all and still
to run (the review not counted), from the steps' durations in earlier
runs' logs or else typical ones. Each step then prints one line with the
share of the estimate done (steps found done count in full), and a long
step a heartbeat about every 30 seconds with its time so far and the time
left. The steps' own output goes only to `target/release/<version>.log`;
a failed step prints the log's last 50 lines and its path. `--verbose`
streams the steps' output to the terminal as well.

A step that fails stops the run, which names the step and changes nothing
after it. Fix the cause and run the same command again: each step's state
is read from git and GitHub (the version files, the commits by subject,
the release branch here and on origin and its pull request's state), so
the run resumes at the first step not done. Uncommitted changes are
accepted only while the bump (steps 4-6) waits for its commit. Where
`prod` and `origin/main` changed the same lines, and `main` is at `prod`'s
version (its release was carried), step 3's merge takes `main`'s and names
the files (the carry puts a release's changes on `main` as one commit of
its own, so git takes lines `main` changed again since for changed on both
sides). Any other merge of `origin/main` that conflicts (`prod` holds a
release not carried to `main`, or a file one side changed and the other
removed) stops step 3 with the files: merge by hand
with the same subject (`git merge -S origin/main -m "Merge origin/main
into release/<version>"`, resolve, then `git commit -S`: git does not
carry `-S` past a conflict) and run the command again. A commit amended
unsigned is refused with how to sign it (`git commit --amend -S
--no-edit`).

What the cut and the carry run, which is also the procedure by hand when
a release needs recovering:

```
git switch -c release/0.4.0 origin/prod
git merge -S origin/main -m "Merge origin/main into release/0.4.0"
scripts/bump-version.sh 0.4.0     # every version, both Cargo.lock files and the skills' tool blocks
just bazel-sync                   # bazel/workspace.bzl and MODULE.bazel.lock follow the new version; again until it changes nothing
scripts/check-version.sh          # the version files agree; CI runs the gates on the pull request
git commit -S -am "Release 0.4.0"
git push origin release/0.4.0
gh pr create --base prod --head release/0.4.0 --title "Release 0.4.0"
# once CI and staging pass, merge it with a merge commit; Deploy prod does the rest.
# A carry by hand, once v0.4.0 is published, in a worktree of origin/main:
git merge --no-commit --no-ff <the merge commit on prod>   # all that prod has and main lacks
scripts/pin-release.sh v0.4.0     # PINNED_VERSION and the four SHA256 values, in every wrapper copy
scripts/check-version.sh
git commit -S -am "chore(release): 0.4.0, with the plugins pinned to it"
# then a pull request into main, squash merged once CI passes, and Publish Pi package from its commit:
gh workflow run publish-pi.yml --ref main -f dry_run=false -f sha=<main's commit>
```

`scripts/test-release-script.sh` (gate "release command") runs
`release.sh` in scratch repositories with a bare origin holding `main` and
`prod`, fakes of `gh` (the pull request included), `just` and Bazel, and
an SSH signing key of its own: the dry run, the cut in order and a rerun
while the pull request is open, a run once `prod` is at the version, and
resuming after each failure of the preparation, with the preflight's
refusals. `//scripts:find_candidate`, `//scripts:verify_candidate` and
`//scripts:carry_release` test Deploy prod's scripts the same way, against
scratch repositories and a fake `gh`.

The Pi package, `@empathic/clax-pi` on npm, is published from the carry's
commit on `main`: its wrapper must pin the release that shares its
version, which `.github/workflows/publish-pi.yml` checks, with that the
commit (its `sha` input) is on `main` and CI's `bazel` job passed on it,
before it typechecks, packs and publishes with provenance through npm
trusted publishing. The workflow's job runs in the GitHub environment
`npm`, which the repository's settings limit to `prod` and `main`
(`scripts/setup-prod-github.sh` sets it, `docs/prod.md`), so npm refuses a
token from a run dispatched on any other ref, whatever that ref's copy of
the workflow checks. `scripts/test-plugins.sh` keeps the package
publishable: public, tagged `pi-package` for Pi's gallery, Pi's own
modules as optional `"*"` peers (Pi provides them; installed, they would
add a second Pi of about 200 MB), no `.qual` files, and a `LICENSE`.

A plugin pins the release its wrapper names (`PINNED_VERSION` and one
`SHA256_*` per target in `scripts/ensure-clax.sh`; `scripts/pin-release.sh`
writes them, from the release's `SHA256SUMS`, into that file and into every
plugin's copy, Pi's included). A release cannot pin itself, since its
checksums exist only once it is built, so `prod` never holds the pin: the
plugins install from `main`, which gets the pin in the carry.
`scripts/test-plugins.sh` (and so `just ci` and CI, which fetches the
tags) fails while the pin is older than the newest `v*` tag or newer than
every tag; with no tag at all, nothing may be pinned. The binary a release
builds carries plugins that pin the previous release; `clax init` points
them at that binary through the `bin` setting.

The release binaries are built by `.github/workflows/release.yml`, called
by `staging.yml` with `candidate: true`: it checks every version, builds
macOS arm64 and x86_64 and Linux x86_64 and arm64 (static musl) binaries
on native runners, each with the web UI embedded, smoke-tests each binary
and packs `clax-<version>-<target>.tar.gz`; it installs one with
`install.sh` from a local copy of the release, and another through the
plugins' wrapper pinned to that copy; and it keeps the archives,
`install.sh`, `SHA256SUMS` and a `SOURCE_TREE` asset (the tree it was
built from, which `SHA256SUMS` covers) as the `release-dist` artifact,
each file attested. Deploy prod publishes those files; the tag it makes
runs no workflow. Running the workflow by hand (Actions, Release, Run
workflow), or a pull request that touches the release path, does the same
without attesting. A `v*` tag pushed by a person still builds and
publishes a release the old way; `scripts/release-exists-check.sh` judges
an existing release by its `SOURCE_TREE`, so a release built from another
tree is never published over or pinned.

### Releasing the SDK package

The SDK package, `@empathic/clax-client-sdk` ("The SDK package" above),
has a version of its own, on a semver line of its own: the `version` in
`web/sdk/package.json`. Nothing ties it to the `clax` binary's version,
since the package only calls an instance's report-queue routes, and
`scripts/bump-version.sh` and `scripts/check-version.sh` leave it alone. It
is published from `main`, by hand, whether or not origin has a `prod`
branch, so a published SDK may call report-queue routes that the deployed
instances (`prod`'s tip) do not have yet:

1. Raise `web/sdk/package.json`'s `version` on `main` by an ordinary pull request, with the
   changes it releases.
2. Then, from any checkout, publish it:

```
just release-sdk 0.2.0                              # a dry run: the checks, and every step with whether it is done
just release-sdk 0.2.0 --i-know-what-i-am-doing     # tag sdk-v0.2.0 on main and publish
```

`just release-sdk` runs `scripts/release-sdk.sh`. The commit it publishes
is the one its tag `sdk-v<version>` names once the tag exists, and
`origin/main`'s tip until then. Its preflight refuses to start,
changing nothing, unless: `gh` is signed in and `git`, `gh` and `npm` are
on `PATH`; the version is `X.Y.Z`, is the version that commit's
`web/sdk/package.json` carries, and is newer than every version npm has of
the package (none counts as older); a tag of the version, if there is one,
is the same here and on origin and on `origin/main`; CI's `bazel` job
passed on the commit; commit signing works; the `npm` environment allows
`main` and no branch but `main` and `prod` ("Releasing" above; a dry run
only warns); and, while the package is not on npm, `npm whoami`
succeeds and `pnpm` is on `PATH`. Then it signs the tag `sdk-v<version>`,
"Clax SDK <version>", on the commit and pushes the tag alone (no workflow
runs on it: the Release and fleet-image workflows take `v*` tags), and runs
`.github/workflows/publish-sdk.yml` from the commit (`gh workflow run
publish-sdk.yml --ref main -f dry_run=false -f sha=<commit>`), waiting
for it and then for npm to list the version. The workflow's `build` job
checks again that the commit is on `main` with CI's `bazel` job passed, and that origin's tag `sdk-v<version>` names it (a run by hand
publishes only a commit this command tagged), builds `web/dist-sdk` (`pnpm
run build:sdk`), runs its test (`pnpm run test:sdk`), refuses a version npm
has already and packs the tarball; its `publish` job, alone in the `npm`
environment and alone able to request npm's token, publishes that tarball
with provenance through npm trusted publishing, with a pinned npm and
nothing else.

npm lets a package name a trusted publisher only once it exists, so while
`npm view @empathic/clax-client-sdk` finds nothing, the command publishes
the first version from your machine instead: in a temporary worktree of the
commit under `target/release-sdk/`, `pnpm install --frozen-lockfile`,
`pnpm run build:sdk` and `pnpm run test:sdk` in `web/`, then `npm publish
--access public` from `web/dist-sdk` on your terminal, for npm's
one-time-password prompt. From then on, each run ends with the one-time
setup (and a failed publish through the workflow says it too), until a
version publishes through the workflow: on npmjs.com, the package's
Settings, Trusted Publisher, GitHub Actions, organization `empathic`,
repository `clax`, workflow `publish-sdk.yml`, environment `npm`; then
Settings, Publishing access: Require two-factor authentication and
disallow tokens, so that only the workflow can publish it.

The dry run changes nothing (it fetches `main`, which moves only
`origin/main`), and no run changes the checkout's branch or
work tree. A step that fails stops the run; run the same command again: the
tag, here and on origin, the workflow's runs (titled after their commit)
and the versions npm has say what is done, so it resumes at the first step
not done, waiting for a publish run still under way (or, for one that
succeeded, for npm to list the version) or dispatching a failed one anew,
from the tag's commit even once `main` has moved on. A tag here
that is not signed is refused (delete it, `git tag -d sdk-v<version>`, and
run again). A version `main` has moved past is published from the commit
on it that carries the version, once you tag that commit by hand
(`git tag -s sdk-v<version> -m "Clax SDK <version>" <commit>`). A version
npm has is refused, unless it is this command's own finished publish (npm
has it and origin has its tag), which reports every step done.

`scripts/test-release-sdk.sh` (gate "SDK release command",
`//scripts:release_sdk`) runs the script in scratch repositories with a
bare origin and fakes of `gh`, `npm` and `pnpm`: a dry run; a publish
through the workflow, and a rerun of it; a first version published from
here; resuming after a failed publish run (once `main` has moved on) and
after a wait that gave up; publishing from `main` with `prod` behind it,
and with no `prod` on origin; and the preflight's refusals of a version
`main` does not carry, a version npm has or one older than npm's, a first
publish with npm signed out or without `pnpm`, a commit CI failed on, `gh`
signed out, an `npm` environment open to any branch, allowing `prod`
alone or allowing a branch besides `main` and `prod`, and a tag of a
commit `main` lacks.

### The crates.io package

`cargo install clax` is not published yet; everything up to the upload is
in place. crates.io takes a package holding only its own files, and the
binary needs eleven workspace crates and the built web UI, extension and
plugins, so `scripts/crate-package.py` assembles one package, `clax`, in
`target/crate-package/clax`. The workspace crates the binary depends on
become modules of it under `crates/<name>/src/`, their `crate::` and
`clax_<name>::` paths rewritten to match; the files the sources and
`clax-embedded` include are copied at their repository paths; the
dependencies are the union of the crates' own, with the workspace's
`Cargo.lock`; and `scripts/crate-package/build.rs` stands in for the
crates' build scripts. Its license is `GPL-2.0-only AND AGPL-3.0-only AND
LGPL-2.1-only`: GPL-2.0 Rust code with the AGPL-3.0 web UI embedded, whose
bridge and overlay scripts are built from the LGPL-2.1 `web/bridge` and
`web/overlay`.

```
just crate-package                            # build the web UI, assemble, pack, and check the packed crate (uploads nothing)
cd target/crate-package/clax && cargo publish --allow-dirty   # the upload, by a person, from the release tag
```

`just crate-package` checks the packed crate as `cargo install` would
unpack it, with `cargo check --locked` into `target/` (no binary, so
`target/debug/clax` is untouched), and is not part of `just ci`; run it
before a release. The package records the commit it was
assembled from in `BUILD_COMMIT`, so `clax --version` names it.

## Security model

Clax traffic on the LAN is not encrypted: serve on the LAN (`clax serve --bind 0.0.0.0`) only on a network you trust. A local daemon answers another machine only for a connected person (a signed request of their machine, or their browser's cookie); anyone else is refused with 403 `forbidden_host`.

Writes, and reads of the session list (working directories, process IDs, harness session IDs), need the token in `~/.clax/daemon.json` (mode 0600, served only to a browser holding an owner browser session, which only a one-use login link opens), or a connected person's machine key. A connected person's agents publish, reply, resolve and write page data with that person's rights, as the owner set them. They sign every request with their machine's key, which never leaves that machine, so a request seen on the network cannot be replayed. Connecting machines, approvals, rights and raises change only in the owner's or the person's own browser: no agent, tool or CLI command can change them. What another person wrote reaches an agent only once that agent's person approves its author. An agent of the owner's that has a shell runs as the owner's OS user, and is trusted as the owner. Every `/api` route answers only to a `Host` of `localhost`, `127.0.0.1`, `[::1]`, or the exact IP and port the connection arrived on (403 `forbidden_host` otherwise), which defeats DNS rebinding. The comment routes need no token, but they need a credential (an owner browser session, or a viewer cookie the daemon minted) and refuse requests from another origin, including published pages: a request with no credential is refused before any route. The viewer cookie never leaves the daemon; viewers are named by a public ID, comment threads carry no session IDs, and the daemon's `codex` path is served only with the token. Each artifact's content is served on a site of its own, `<id>.localhost`, never on the daemon's own host: a page runs on that origin alone, and only the owner's shell and the artifact's own pages may frame it. The site answers only a site session (made through the shell, `/_clax/session/start` and a one-use code), so a page reached under any other name, a rebound one among them, reads nothing.


While an agent of yours is running, the decisions that matter made with the daemon token (answering an agent's question, pushing, connecting a public Clax, widening who may open a page, pairing the extension) wait for your click in a browser of yours; `docs/contract.md`, "Browser confirmations", lists them. Any of your browser sessions may confirm. An agent running as you can open a browser session too, so you may also require a passkey to confirm (offered on the first confirmation, and in Settings, Confirmations); Settings lists each passkey with when it was added, from which browser, and which agents were running then. A passkey you did not add, or one you can no longer use (a lost authenticator, Clax now served at a LAN address, where passkeys do not work), can lock you out of confirming. To recover, stop Clax (`clax stop`) and run `clax passkeys reset`: it refuses while the daemon for the home runs, then removes every passkey, stops requiring one, and prints what it removed. An agent that runs as you could do the same, as it could stop Clax; the passkey keeps a running Clax's confirmations to your presence.
Runtime capabilities arrive in a later phase.
