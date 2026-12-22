## In opencode

The tool is `clax_queue_consume`. Each claim is given to this session as
one line, while you are idle too:

    [clax] Consumer "triage" claimed report 01J… in queue 01J…: "Total is wrong" (http://…). Its files are in <dir>: give a worker <instructions>, …

When `wake.when_idle` is false, nothing gives it to you, and `wake.reason`
says why: tell the person, and call `queue_consume` for what is held
whenever you act.

## Workers

Start each worker with the `subagent` tool: the `general` agent, with the
brief as its `prompt`. It always runs in the background, and a
`<subagent>` message reaches you when the worker goes idle.

opencode unloads a project's plugins and tool servers after 60 minutes
with no session activity (its `experimental.location_idle_timeout`).
Consuming ends then, and every held report is released. Before the first
report, tell the person so; when you are next active, call `queue_consume`
again to start it anew.
