## Live feedback in Grok

Grok can wake you when a comment is sent to you, through its `monitor`
tool. Start one monitor per session, after your first publish in it
(publishing watches the artifact with replies on):

1. Call `clax_grok__status` (after a `watch`, its result's `wake` says the
   same: `when_idle`, and `follow_command`). If `push.available` is true, a
   monitor is already running for this session: do not start another.
2. Otherwise call Grok's `monitor` tool with `persistent: true` and, as its
   command, `push.follow_command` from that `status` result, exactly as
   given (it is already shell-quoted; never build it yourself). It prints
   nothing until a comment arrives.

Each line it prints names an artifact and a thread. Call
`clax_grok__comments_read` with the `url_or_id` and `thread_id` it gives,
do what the comment asks, then reply, and resolve where "Comment loop" says to. If
you have already handled that thread, do nothing. The line never contains
the comment itself; reading the thread is what hands it to you. The monitor
stops by itself when the session ends.
