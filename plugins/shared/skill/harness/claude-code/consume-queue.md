## Workers in Claude Code

The tool is `mcp__plugin_clax_clax__queue_consume`.

Start each worker with the Agent tool, in the background, as a
general-purpose agent, with the brief as its whole prompt. Claude Code
tells you when each one finishes.

A background agent cannot stop to ask the person for a permission: a step
it is not allowed fails. A worker makes a git worktree, edits and commits
there, runs tests, and writes `outcome.json` in the report's directory,
which is under the system temp directory. Before the first report, tell
the person that workers need those allowed (in the session's permission
mode or its allow rules), or reports will come back released.
