# Pull request walkthroughs

Every pull request is expected to come with a walkthrough: one page on
clax.dev that shows the change, with stills of the parts that matter, so a
reviewer sees what changed before reading the diff. The pull request's
description links to it.

It is expected, not enforced: nothing blocks a pull request without one.
When you cannot make one (no Clax tools in the session, the browser tests
will not run), say so in the description with the reason and open the pull
request anyway. Dependency bumps and release pull requests do not need one.

The session that wrote the change makes the page, before it opens the pull
request. It knows why the change exists, and it has the tests at hand.

## 1. Pick what to show

One to three moments: the screens or interactions a reviewer would ask to
see. For each, decide whether it is a before/after pair (something that
looked or behaved differently) or a still (something new). Light and dark,
or desktop and phone, only when the change is about them.

A change with nothing to see in a browser (a route, a store rule, a CLI
command, a build change) gets a diagram or a command and its output
instead. Never draw a screen: a picture of Clax on this page is a capture
of Clax.

## 2. Capture from the browser tests

Clax has no mock app: its browser tests (`web/e2e`) run the shell against
a real daemon in a scratch home, with a scripted Messages API
(`fake-messages.ts`) where ClaxBot is involved. The test that covers a
change already builds the state a reviewer wants to see, so the captures
come from it.

In that test, photograph each moment with `walkthroughShot` from
`web/e2e/walkthrough.ts`, after the assertions that prove the state is
there:

```ts
import { WALKTHROUGH_DIR, walkthroughShot } from "./walkthrough";

await expect(page.getByRole("list", { name: "Steps" })).toContainText("Reading the page first.");
await walkthroughShot(page, "run-steps");                                  // the whole page
await walkthroughShot(page, "more-menu", { clip: page.getByRole("menu") }); // one element
```

It writes nothing unless `CLAX_WALKTHROUGH_SHOTS` names a directory, so
the test runs as before everywhere else. Put shots that need extra steps
(another viewport, a theme) under `if (WALKTHROUGH_DIR)`. Then run the one
spec with captures on:

```sh
SHOTS="$PWD/target/walkthrough/shots"; mkdir -p "$SHOTS"
bazelisk test //web:e2e_rest --test_arg=--grep --test_arg=<spec name> \
  --test_env=CLAX_WALKTHROUGH_SHOTS="$SHOTS" --sandbox_writable_path="$SHOTS"
```

(`e2e_rest` holds most specs, `e2e_smooth`, `e2e_smooth_pages` and
`e2e_smooth_inspect` the staged page loads' (`*-smooth.spec.ts`,
`pages-smooth` in the second, `inspect-smooth` in the third); `web/playwright.config.ts` names the others'
projects.) This runs on this machine, since the test drives a local
browser: it is the final check before the push, not an inner loop.

For a before/after pair, run the same spec from a worktree of the base
(`git worktree add --detach .claude/worktrees/walkthrough-base "$(git
merge-base origin/main HEAD)"`), with the capture calls added there too,
into another directory. Remove that worktree when you are done.

- Clip to the part that changed, not the whole window, unless the layout
  is the change. A pair shown side by side gets half the page each: clip
  it, or stack the two (`class="pair stack"`).
- Open every file it wrote and look at it before you use it. A capture of
  a loading screen or the wrong state is worse than none.

## 3. Write the page

Copy `docs/pr-walkthrough/template.html` outside the repository, fill it,
and delete what you do not use. Put the captures beside it in `shots/`.

- About one screen. One or two sentences of why; one line under each
  capture saying what to notice.
- "Where to look" names the two or three files that carry the change.
- "Not in this change" says what a reader would expect and will not find.
- The page can be opened by people outside the repository. It shows the
  test's data only: no secrets, no real names, nothing of the code beyond
  what the captures and file names show.

## 4. Publish and link

With the Clax tools pointed at clax.dev:

1. `publish` the page, with the captures as `files` under `shots/`.
2. `publish_public` it. This asks the person to approve making it public;
   if they decline, keep the private page and say in the description that
   the walkthrough is not public.
3. Put the URL first in the pull request's description:

   ```markdown
   **Walkthrough:** https://clax.dev/…
   ```

When a later push changes what the page shows, capture again, `publish` a
new version of the same artifact and `publish_public` it again. The link
stays the same.
