A page can also live on a hosted Clax the person is signed in to, such as
clax.dev: pass its `url` (not its ID alone) and the tools work on it there.
When the person asks to keep their Clax pages on one ("keep my Clax pages
on clax.dev"), call `connect_instance` with its address and
`new_artifacts: true`. They answer on that Clax's own approval page; once
they agree, `publish` makes new artifacts there. Tell them what the result
says, and never change where new artifacts go any other way.
