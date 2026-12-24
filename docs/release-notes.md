# Release notes

What changes for people using Clax, writing pages for it, or running it,
from one release to the next. Newest first.

A pull request that changes what any of them sees adds its note here, under
the heading of the next version (it makes the heading when there is none).
A release's pull request and its GitHub release open with the notes this
file gained since the release before (`scripts/release-changelog.sh`), then
list the commits; a note goes out with the first release that holds it,
whichever heading it is under.

## 0.14.0

### Pages

- **One clax can frame another.** A page's declaration names the claxen it
  frames (`capabilities.frame.sites`) and who may frame it
  (`capabilities.frame.share`, a list of artifact IDs or `"*"`), 16 at most
  in each. Each framed clax waits for a person's approval, entry by entry,
  as a `net.hosts` entry does; the approval bar lists them as "other
  claxen".
- **`net.fetch` takes http URLs, and `"*"` for any site.** An http URL on
  its default port is asked over https first, and over http only when https
  gives no answer within 5 seconds; the answer's `url` says which scheme
  answered. `capabilities.net.hosts` takes `"*"`, which stands for every
  host: it is approved and revoked as one entry, and Clax shows it as "any
  site". A URL of another scheme is refused as `invalid_argument`; the code
  `https_only` is gone.

### Attribution

- **Every write names its author, and none is shown as the owner's by
  default.** A version ClaxBot published for another person is credited to
  that person, and its replies read "ClaxBot (for that person)". Work
  recorded before authors were required reads "Unknown author".
- **API clients:** a publish, create, restore, fork, draft, upload, app
  bundle or text change with no author is refused with 400
  `author_required` (docs/contract.md, "Attribution").

### Running Clax

- **Migrations 80 and 81 run on upgrade.** 80 adds `comments.agent_person`.
  81 removes `frame.sites` from approvals recorded before `frame` was a
  capability, so those sites wait for approval; `frame.share` is kept.
- **Hosted:** a clax's live sockets (pointers, selections, typing, drafts)
  are held by a Durable Object of the clax's own (`ClaxShellDo`, binding
  `CLAX_SHELL`, Worker migration tag `v6`), not the instance's. The daemon
  is unchanged.
