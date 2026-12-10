## Waking an idle session

In Claude Code an idle session is woken by a notice, which says only that a
comment is waiting. A notice is one line, either from the Clax channel as
`<channel source="plugin:clax:clax" artifact_id="…" thread_id="…">`, or
printed by `clax feedback follow`:

    [clax] New comment on "<title>" (<url>), thread <thread ID>. Call comments_read with url_or_id "<artifact ID>" and thread_id "<thread ID>" to read it; if you have already handled it, do nothing.

It does not contain the comment. Call `comments_read` as it says, then
handle the comment as in "Comment loop". If you have already handled that
thread, do nothing.

After `watch`, read its result's `wake`; after your first `publish` in a
session (publishing watches), call `status` and read `push`. Then:

- `wake.via` is `"follower"` (`push.tier` is `"follow"`): a follower
  already runs. Start nothing.
- `wake.via` is `"channel"` (`push.tier` is `"channel"`, `sure: false`):
  the session was launched with the Clax channel, and notices arrive
  through it. Start nothing, and tell the person once, in chat: "If
  Claude Code said the Clax channel was blocked when it started, relaunch
  without the channel flag so I can be woken." Claude Code does not tell
  Clax whether it loaded the channel.
- `wake.when_idle` is false with `follow_command` (`push.tier` is null):
  start `wake.follow_command` with the Monitor tool (`timeout_ms`
  1800000). Each line it prints is a notice that wakes you; handle each
  one. When the monitor expires, start it again. Without Monitor, run
  `wake.follow_once_command` (`status`'s `push.follow_command`) with the
  Bash tool and `run_in_background: true`: it exits when a comment
  arrives, which wakes you; handle it, then run the same command again.
  Keep exactly one follower running. Stop restarting it when the person
  says to stop watching for comments. If it exits with no output, the
  session has ended. Do not restart it.
- Neither: nothing can wake this session while it is idle. Tell the
  person that their comments reach you when you next act.

If you end your turn with a watch armed and nothing to wake you, the Stop
hook says so once, with the commands.

Never start a follower in a session launched with the channel, even when
`push` briefly reads unavailable while the channel reconnects; the Stop
hook does not ask for one there either.
