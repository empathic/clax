# Working on Clax as an agent

`docs/usage.md`'s "Developing Clax" section covers the loops, the gates and the
test layout. This file adds the rules an agent must follow in this
repository.

## Pull requests

- Before opening a pull request, make its walkthrough: a one-page visual
  summary on clax.dev with captures from the browser tests, linked first
  in the description. The steps are in `docs/pr-walkthrough.md` (in Claude
  Code, the `pr-walkthrough` skill). It is expected, not required: when you
  cannot make one, say why in the description. Dependency bumps and
  release pull requests are exempt.
- Link to a pull request on Changeling, never on github.com: whenever you
  give a person a pull request's address, or open one in their browser,
  use `https://changeling.io/gh/empathic/clax/pull/<number>`. The same
  holds for a compare
  (`https://changeling.io/gh/empathic/clax/compare/<base>...<head>`). `gh`
  and the GitHub API still take GitHub's own addresses; only what a person
  opens changes.

## Quality annotations: qualifier

This repository keeps findings, risks, deferred work, paths not taken and
questions for the owner in `.qual` files next to the code, written with
[qualifier](https://github.com/empathic/qualifier). Read its guide whole
before the first record of a session: `qualifier agents`, then every topic
it lists (`qualifier agents <topic>`). With the qualifier plugin installed,
run it through the command the plugin's session context gives.

- **Before editing a file**, run `qualifier threads <path>` and read what is
  open on it.
- **Record** what the next person to touch the code would want to know,
  pinned to the lines it concerns (`qualifier record concern
  path:start:end "…"`): a review finding left for later, an accepted risk
  (`waiver`), an option not taken (`alternative` with a `revisit:` tag).
  Not scratch notes, not what belongs in the commit message.
- **A `blocker`** is only a defect a user would hit before merge; its
  detail opens with a `Failure:` line naming the inputs that break.
- **A question for the owner** is a record tagged `status:needs-decision`;
  `qualifier threads --status needs-decision` lists them.
- **Close** only a record your own session wrote, or one your own commit
  fixed, with evidence (a passing test, or a command and its output) and
  `--ref git:<sha>`, in a separate commit. Propose every other close to
  the owner. `wontfix` and design decisions are the owner's.
- **Records stand alone:** cite repository paths, line ranges, record IDs
  and command output, never a brief, a prompt or a conversation.
- More than two writes go in one `qualifier record --stdin` batch, written
  to a file outside the repository and dry-run first.
- Before merging a branch, `qualifier diff main` lists what it added,
  closed or left drifted.

## Code

- Each crate depends only on the crates above it in the layering that
  `docs/usage.md` ("Developing Clax") describes and the `ALLOWED` map in
  `scripts/check-crate-layers.py` defines and checks. Test support lives in
  `clax-testkit` and `clax-fake-exe`; no crate turns on another's features
  for tests.
- No `unsafe`: the workspace lints forbid it (`unsafe_code = "forbid"` in
  `Cargo.toml`).
- Two exceptions, approved by the owner, each in a crate that denies `unsafe_code` instead of forbidding it: `crates/clax-embed` allows it only in `src/ffi.rs`, on its four exported C functions (`clax_embed_open`, `clax_embed_call`, `clax_embed_subscribe`, `clax_embed_close`) and the one `std::slice::from_raw_parts` each of `clax_embed_open` and `clax_embed_call` makes of its byte arguments; and the Worker's SQLite VFS, `crates/clax-worker/vfs`, allows it only on the one statement in `src/lib.rs` that registers the VFS with SQLite (`rsqlite_vfs::register_vfs`, an `unsafe fn`), under its `SAFETY` comment. `//scripts:no_unsafe` fails on any other `unsafe`, any other `allow(unsafe_code)`, and any other crate that does not take the workspace's lints.
- Never create hard links, in code, tests or scripts.
- Tests are fast and load-tolerant: no sleeps standing in for a condition,
  no wall-clock budgets in any check, injected clocks for timing rules.
  The languages' linters enforce it in test code, never in product code
  (clippy's `disallowed-methods` in `clippy.toml`, oxlint's
  `clax-timing` rules, `//apps/clax_app/timing_lint`,
  `scripts/check-test-timing.sh`; docs/usage.md, "Developing Clax", has
  the rules and the one-site exemption forms). A new `#[cfg(test)]`
  module carries `#[warn(clippy::disallowed_methods)]`.
  Performance is measured on demand (`just perf`) and gates nothing. The whole check suite stays under two
  minutes on a warm cache.
- Never wait on processes by `pgrep -f`/`pkill -f` patterns: use the PID
  you started, or an exit file, with a timeout.
- Doc comments and commit messages describe the contract or the change,
  never the conversation that produced it or a rating of its quality.
- Write "ID" in prose, never "id" (except as a literal symbol in code).
- Write American English everywhere: code (identifiers, comments, doc
  comments), UI text, docs, tests, commit messages, pull requests and
  `.qual` records. "color", "behavior", "serialize", "canceled", never
  "colour", "behaviour", "serialise", "cancelled". The exceptions are
  names this repository does not choose (a dependency's API, a
  specification's term) and text quoted from elsewhere.

## Builds, tests and gates on macOS

- Worktrees build with Bazel: whenever `bazelisk` or `bazel` is on PATH,
  every `just` recipe (`just ci`, `just test`, `just web-test`, `just dev`,
  `just watch`, `just install`, …) runs Bazel, with one cache every
  worktree shares (`docs/bazel.md`). Never run `cargo build`, `cargo test`,
  `cargo nextest` or `pnpm install` in a worktree except through a
  `-native` twin (`just ci-native`, `just test-native`, …): each makes a
  `target/` or `node_modules` of gigabytes. Without Bazel the recipes fall
  back to the native tools and say so; report such a result as native: CI
  gates on Bazel. After any `Cargo.toml` or `Cargo.lock` change run
  `just bazel-sync` and commit the result; after removing worktrees run
  `just bazel-gc`. For rust-analyzer, `just rust-project`.
- Empathic's members share a build cache, barnburner. If
  `~/.config/barnburner/bazelrc` exists, turn it on once in each new
  worktree, before its first build; every `just` recipe then uses it:

  ```sh
  if [ -f ~/.config/barnburner/bazelrc ] && ! grep -qs barnburner user.bazelrc; then
      printf '%s\n' "try-import $HOME/.config/barnburner/bazelrc" \
          'build --config=barnburner' >> user.bazelrc
  fi
  ```

  Without that file, skip this: builds work the same, only slower.
- macOS assesses every new executable on its first run, one at a time.
  Never `cp` over an existing binary (it is killed on exec). Bazel runs
  each output base's `clax` once before any test does; natively, give tests
  a binary kept by content: `CLAX_TEST_BIN="$(scripts/stable-bin.sh
  target/debug/clax target/clax-bin/debug)"`. Install test helper programs
  once (`clax-fake-exe` in Rust, `fake-exe.ts` in `web/e2e` and
  `plugins/pi/test`) rather than
  writing a fresh executable per run.
- While working, run `just test-affected`; it runs the tests downstream
  of your changes, as the build graph says (`just test-affected main` for
  the whole branch, `--list` to see them). Run `just check` (or `just ci`)
  once before the branch merges. A lane that fails in code you did not touch is rerun alone and
  both results reported.
- Run anything longer than a minute or two in the background, log it to a
  file inside your own worktree (`target/…`, git-ignored; a log there is
  no build), never a shared scratch directory, and wait in bounded
  stretches.

## Homes, daemons and git

- Never run an unmerged build against the owner's `~/.clax` or its daemon
  on 7480. Use `just watch`/`just dev` (the checkout's dev home: `~/.clax-dev`,
  or a linked worktree's own `~/.clax-dev-<name>`), or a scratch
  `CLAX_HOME` on a free port, and stop any daemon you start by its PID.
- Migrations are numbered contiguously in
  `crates/clax-store/src/migrations.rs`; a branch takes the next free
  number on main and renumbers if another branch lands first. A branch
  edits its own unmerged migrations in place; dev homes migrated by its
  earlier builds are reset, not upgraded.
- Don't change shared git configuration (for example `rerere`), and don't
  use bare `git stash` across worktrees.
- Commits are signed by the owner. Agents commit with
  `git -c commit.gpgsign=false commit`; never push unsigned commits, and
  never file, close or comment on issues or pull requests unless asked.
