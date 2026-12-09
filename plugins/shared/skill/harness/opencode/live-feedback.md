## Live feedback in opencode

The Clax plugin wakes you when a comment is sent to you: after your first
clax tool call in a session it follows that session's comments, and each one
arrives as a message starting with `[clax]` that names an artifact and a
thread. Start nothing yourself, and do not run `clax feedback follow`. Call
`comments_read` with the `url_or_id` and `thread_id` it gives, do what the
comment asks, then reply, and resolve where "Comment loop" says to. If you
have already handled that thread, do nothing. When the session goes idle,
the plugin also hands you every comment still waiting, in one message.
