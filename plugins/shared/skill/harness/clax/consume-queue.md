## In Codex

The tool is `mcp__clax__queue_consume`. Do not run `clax queue consume` in
the shell: Codex's sandbox keeps a shell command from the network.

Each claim is pushed into this session as one line, while you are idle
too:

    [clax] Consumer "triage" claimed report 01J… in queue 01J…: "Total is wrong" (http://…). Its files are in <dir>: give a worker <instructions>, …

When `wake.when_idle` is false, nothing pushes it, and `wake.reason` says
why: tell the person, and call `queue_consume` for what is held whenever
you act.

## Workers

Start each worker with `spawn_agent`, with the brief as its message and,
where the tool lets you choose, none of this conversation's turns.

Codex's default sandbox keeps the repository's `.git` read-only, so a
worker's `git worktree add` and `git commit` fail inside it. Add this line
to each worker's brief:

> Run the git commands that write (`git worktree add`, `git commit`) with
> escalated sandbox permissions.

Before the first report, tell the person that each worker will ask their
approval for those commands, unless Codex was started with permissions
that allow them. Writing `outcome.json` needs no approval: the report's
directory is under the system temp directory, which the sandbox lets a
worker write.

Codex does not wake you when a worker finishes. Nothing is lost: Clax
posts the worker's outcome without you. Do "When a worker ends" the next
time you are woken or your person writes; do not keep a turn going to
wait for workers.
