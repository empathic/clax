## Workers in opencode

The tool is `clax_queue_consume`.

Start each worker with the `subagent` tool: the `general` agent, with the
brief as its `prompt`. It always runs in the background, and a
`<subagent>` message reaches you when the worker goes idle.

opencode unloads a project's plugins and tool servers after 60 minutes
with no session activity (its `experimental.location_idle_timeout`).
Consuming ends then, and every held report is released. Before the first
report, tell the person so; when you are next active, call `queue_consume`
again to start it anew.
