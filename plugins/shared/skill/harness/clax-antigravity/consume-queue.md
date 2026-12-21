## Workers in Antigravity

The tool is called through `call_mcp_tool` with `ServerName:
"clax-antigravity_clax"` and `ToolName: "queue_consume"`. Do not run `clax
queue consume` in the shell: the sandbox keeps a shell command from the
Clax server.

A claim wakes an idle conversation only through an open
`wait_for_feedback`, as `wake.do` says: keep exactly one open, with no
`timeout_s`, and open it again after each claim you handle.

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
