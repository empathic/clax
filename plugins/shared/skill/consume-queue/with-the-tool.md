## Consuming

Clax runs the consuming process for this session, and `queue_consume` is
how you see and steer it.

- **What is held:** `queue_consume` with `queue` alone. Its `held` lists
  every report claimed and not yet ended, each with its `dir` and
  `instructions`; its `ended` lists the last reports done, each with its
  `outcome`.
- **Release a report:** `queue_consume` with `queue`, `release` (the
  report's ID) and a `note`.
- **Stop:** `queue_consume` with `queue` and `stop: true`.
- **If the process dies:** the next `queue_consume` says `running: false`
  with its `error`. Tell your person, and call `queue_consume` again to
  start anew. What it held stays claimed for up to ten minutes, then is
  offered again.
