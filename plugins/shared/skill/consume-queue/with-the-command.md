## Consuming

Here you run `clax queue consume` yourself, with the commands
`queue_consume` gave you. Run them exactly as given: they are already
shell-quoted, so never build or change one. `queue_consume` holds nothing
in this harness; it only gives the commands.

Each line the command prints is an event, as JSON:

- `{"event":"consuming","queue":…,"consumer":{…},"parallel":…}`:
  consuming has started, as that consumer.
- `{"event":"claimed","report":…,"url":…,"title":…,"dir":…,"instructions":…}`:
  a report was claimed. This is the claim of step 2.
- `{"report":…,"url":…,"outcome":…}`: a report ended. Its `outcome` is
  `fix`, `reply` or `release`, or `lost` when the claim was lost before
  an outcome was posted; `failed` says why when something went wrong.

So:

- **What is held:** every report with a `claimed` line and no later
  outcome line. Keep that in your note.
- **Release a report:** write `{"outcome":"release","note":"<why>"}` as
  `outcome.json` in the report's `dir`, in one write. The command posts it
  and prints the report's outcome line.
- **Stop:** stop the task that runs `consume_command`.
- **If the command exits by itself:** its error output says why, such as
  a Clax this machine is not signed in to (the person runs `clax remote
  add <origin>`). Tell your person. What it held stays claimed for up to
  ten minutes, then is offered again.
