---
description: Wait for comments sent to you and act on each as it arrives
argument-hint: "[artifact ID or URL]"
allowed-tools: Bash(${CLAUDE_PLUGIN_ROOT}/scripts/ensure-clax.sh:*), mcp__plugin_clax_clax__wait_for_feedback, mcp__plugin_clax_clax__comments_read, mcp__plugin_clax_clax__comments_reply, mcp__plugin_clax_clax__comments_resolve, mcp__plugin_clax_clax__publish, mcp__plugin_clax_clax__read
---

## Context

- Artifacts (pinned first, then most recently updated): !`"${CLAUDE_PLUGIN_ROOT}/scripts/ensure-clax.sh" exec list --json`

## Your task

Enter the live comment loop from the skill's "Comment loop" section.

User arguments: $ARGUMENTS

- An artifact given (ID, URL, or title hint): pass it as `url_or_id` to `wait_for_feedback`; otherwise wait on every artifact this session watches.
- Tell the person once that you are waiting for their comments and that they can press "Send to agent" or write `@agent` on a thread.
- Loop: call `wait_for_feedback`; when comments arrive, act on each as in the skill's "Comment loop" (reply with `comments_reply`; `comments_resolve` only when its step 4 says to); then call it again after handling the result, whatever `call_again` says, while the person wants live feedback. Stop when the person tells you to.
