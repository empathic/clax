## In Claude Code

The tool is `mcp__plugin_clax_clax__queue_consume`. Its `wake` has two
commands:

- `consume_command` runs the consumer and writes its events to a file.
  Start it with the Bash tool and `run_in_background: true`. Stop it with
  TaskStop.
- `follow_command` prints that file. Start it with the Monitor tool
  (`timeout_ms` 1800000): each line it prints wakes you. A monitor ends
  after 30 minutes; start `follow_command` again then. It prints the
  file from its start, so ignore the events you have already handled.

Without Monitor, read the events file when a worker ends and when your
person writes, and tell the person that a new report waits until then.

## Workers

Start each worker with the Agent tool, in the background, as a
general-purpose agent, with the brief as its whole prompt. Claude Code
tells you when each one finishes.

A background agent cannot stop to ask the person for a permission: a step
it is not allowed fails. A worker makes a git worktree, edits and commits
there, runs tests, and writes `outcome.json` in the report's directory,
which is under the system temp directory. Before the first report, tell
the person that workers need those allowed (in the session's permission
mode or its allow rules), or reports will come back released.
