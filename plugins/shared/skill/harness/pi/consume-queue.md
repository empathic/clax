## Workers in Pi

The tool is `clax_queue_consume`.

Pi has no subagents of its own. What you do depends on whether a
`subagent` tool is offered to you (the pi-subagents package; when only
`subagents_enable` is offered, the person asking you to consume a queue is
your reason to call it):

- **With `subagent`:** start each worker with `agent: "worker"`, the brief
  as its `task`, and `async: true`. Its completion notice wakes you.
- **Without it:** leave `parallel` at 1 and be the worker yourself. When a
  report is claimed, read its `instructions` and do what it says in this
  thread, ending by writing `outcome.json`; then call `queue_consume` to
  see it in `ended`. Tell the person at the start that this thread is busy
  while a report is worked.

Pi asks the person nothing before a command runs, so a worker needs no
approvals.
