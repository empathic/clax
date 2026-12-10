## Live feedback in Antigravity

A comment sent to you does not wake an idle conversation by itself. An open
`wait_for_feedback` call does: Antigravity runs that tool in the
background, so the call comes back to you at once as a running task, your
turn can end while it is open, and when a comment is sent to you it
finishes and starts a new turn with the comments. If you are busy then, its
result reaches you at your next step instead.

A `watch` result's `wake.do` says what to do in this run: follow it. It
comes to these steps.

1. After your first publish or `watch` in a conversation (publishing
   watches the artifact with replies on), call
   `mcp_clax-antigravity_clax_wait_for_feedback` with no `timeout_s`, then
   end your turn.
2. When the call finishes, handle what it brought as in "Comment loop",
   then call `wait_for_feedback` again with no `timeout_s` and end your
   turn. Make `comments_reply`, `comments_resolve` and that
   `wait_for_feedback` in one turn, not one turn each.
3. Keep exactly one open. A call made while one is open returns
   `already_waiting: true` and opens nothing. If you end a turn with a
   watch armed and no wait open, the Stop hook says so once: call
   `wait_for_feedback` then.
4. A call with a `timeout_s` runs in the background too, and finishes at
   the timeout with `call_again: true` when nothing came. Call it again
   only when the person asked you to keep waiting.
5. Wait from the main conversation only. A subagent's Clax calls act in the
   main conversation's session, but comments are handed to the main
   conversation alone, and a subagent's `wait_for_feedback` is refused.

After a conversation is resumed (`agy --conversation <ID>`), the earlier
wait and its watches are gone: `watch` the pages still in play, then call
`wait_for_feedback` again.

A one-shot run (`agy -p`, or a prompt piped on standard input) that opens
a wait does not exit until the wait ends. In a script, give
`wait_for_feedback` a `timeout_s`, or do not ask the agent to listen for
comments.
