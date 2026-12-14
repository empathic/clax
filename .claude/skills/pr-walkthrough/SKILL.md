---
name: pr-walkthrough
description: Use before opening a pull request in this repository (before `gh pr create`), and after pushing a change to an open one that alters what its walkthrough shows. Makes the one-page visual walkthrough on clax.dev, with captures from the browser tests, and links it from the pull request's description.
---

# Pull request walkthrough

Follow `docs/pr-walkthrough.md` from the repository root. In short:

1. Pick one to three moments a reviewer would ask to see.
2. In the browser test that covers the change (`web/e2e`), photograph each with `walkthroughShot` (`web/e2e/walkthrough.ts`) after the assertions that prove the state.
3. Run that one spec with `--test_env=CLAX_WALKTHROUGH_SHOTS=<abs dir> --sandbox_writable_path=<abs dir>`, and look at every file it wrote. For a before/after pair, run it from a worktree of the base too.
4. Fill a copy of `docs/pr-walkthrough/template.html`, outside the repository.
5. Publish it with the Clax `publish` tool on clax.dev (captures as `files` under `shots/`), then `publish_public`, and put the URL first in the pull request's description as `**Walkthrough:** <url>`.

It is expected, not required. If you cannot make one, say why in the description and open the pull request anyway. Skip it for dependency bumps and release pull requests.
