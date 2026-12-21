## Workers in Grok Build

The tool is called through `use_tool` as `clax_grok__queue_consume`.

Start each worker with `spawn_subagent`: `subagent_type`
`general-purpose`, in the background (its default), with the brief as its
`prompt`. Leave `isolation` unset: the worker makes its own git worktree,
as its instructions say. Grok wakes you when each one finishes.

A worker follows this session's permission mode. In a mode that asks, the
person is asked for each of a worker's git and test commands. Before the
first report, tell the person so.
