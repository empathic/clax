## In Antigravity

The tool is called through `call_mcp_tool` with `ServerName:
"clax-antigravity_clax"` and `ToolName: "queue_consume"`. Do not run `clax
queue consume` in the shell: the sandbox keeps a shell command from the
Clax server.

A claim reaches you through an open `queue_consume` call with `queue` and
`wait: true`. Antigravity runs it in the background, so your turn can end
while it is open; it returns, and starts a new turn, when a report is
claimed or one ends, and its `held` has each claimed report's `dir` and
`instructions`. After you handle what it brought, call it again and end
your turn. Keep exactly one open, and call it from the main conversation
only.

## Workers

Start the workers with `invoke_subagent`, one entry in `Subagents` per
report: `TypeName: "self"`, the brief as its `Prompt`. Each runs in the
background, and its report back wakes you.

A worker's shell commands run in the sandbox, which can write the
workspace and the system temp directory and little else. Add this line to
each worker's brief:

> Make the git worktree under the system temp directory, and ask for
> approval when the sandbox refuses a git command.

Before the first report, tell the person that workers may ask their
approval for git commands. Writing `outcome.json` needs none: the report's
directory is under the system temp directory.
