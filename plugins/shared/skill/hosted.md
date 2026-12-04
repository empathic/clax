A page can also live on a hosted Clax the person is signed in to, such as
clax.dev: pass its `url` (not its ID alone) and the tools work on it there.
When the person asks to keep their Clax pages on a hosted Clax ("keep my
Clax pages on clax.dev"), call `connect_instance` with its address and
`new_artifacts: true`, and call again while the result says `call_again`.
Tell them what the result says: once they agree on clax.dev, `publish`
makes new artifacts there; for any other Clax its `note` gives the command
they run. Never change where new artifacts go any other way.
