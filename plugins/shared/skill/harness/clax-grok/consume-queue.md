## In Grok Build

The tool is called through `use_tool` as `clax_grok__queue_consume`. Its
`wake` has one command, `consume_command`. Start it as a background shell
command with output notifications for the lines that start with `{`
(`notify_on_output` with the pattern `^\{`): each such line is an event
and wakes you after your turn ends, so end your turn rather than wait on
the command. Its other output is progress, not events. A Grok that has a
`monitor` tool runs the command there instead, with `persistent: true`.

Stop that command to stop consuming; it also stops when the session ends.

## Workers

Start each worker with `spawn_subagent`: `subagent_type`
`general-purpose`, in the background (its default), with the brief as its
`prompt`. Leave `isolation` unset: the worker makes its own git worktree,
as its instructions say. Grok wakes you when each one finishes.

A worker follows this session's permission mode. In a mode that asks, the
person is asked for each of a worker's git and test commands. Before the
first report, tell the person so.
