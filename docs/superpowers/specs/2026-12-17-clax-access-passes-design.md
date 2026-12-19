# Access lives with the clax: passes, tickets and generations

Status: approved to build, 2026-12-17; built, and stated here as built,
except the two parts marked "not built yet". This is the protocol that replaces the copy of each clax's access the instance
pushes to its object (`crates/clax-http/src/site_host.rs`).

## Parts

- **Instance** (one Durable Object): people, sign-in sessions, agents, the
  gallery and inbox. The authority for whether a session is live.
- **Shell object** (one per clax): the clax's access record (shares, link,
  open to the world). It decides every change to it and issues passes.
- **App object** (one per clax): serves `<ID>.clax.run`. It keeps three
  facts about access: the largest generation it has seen, with whether the
  site is open to the world and the shell object's public key that came with
  it, and the sessions that ended within the hard limit. It keeps no access
  list.
- **Worker**: routes; keeps no state.

## Credentials

- **Session cookie**: long-lived, read by the instance alone.
- **Ticket**: signed by the instance for one live session: session, person,
  issue time, when the session itself expires, and the person's revision and
  rights (rule 8). Lives 5 minutes. The instance issues none for an ended session.
- **Pass**: signed by the shell object for its own clax: clax, person,
  level, session, the clax's generation when issued, and `proved`, the issue
  time of the ticket it was last proved with, and when its session expires. A
  pass for one clax is refused at every other.
- **Link pass**: a pass for someone who opened the clax by its link and has no
  session. The shell object issues it on the link alone, with no ticket and no
  session; `proved` is when the shell object last found the link on. Rules 6
  and 7 do not concern it: turning the link off raises the generation.

Signatures use key pairs. Each shell object makes its own random key and keeps
it in its storage, so one object's storage signs for one clax alone. It tells
its app object the public key with each generation, and again when the app
object asks (rule 3). The app object verifies; the Worker only routes, since
it keeps no state to hold a clax's key in. The instance signs tickets with a
key of its own, whose public key it gives a shell object with each notice and
answer.

## Handing a browser its pass

A pass never appears in an address, or in a response body or a message a page
can read. The instance gets the pass (rules 5 and 6, or a link pass) and has
the clax's shell object hold it under the SHA-256 of a random code that is
single-use, lives 60 seconds and is bound to the browser's state. The browser
is given the code alone and sent to `<site>/_clax/session?code=&state=&next=`:
a framed page by the shell, which navigates its frame there; a tab of its own
by `/site-signin` on the instance's origin, which redirects there.

The state is a secret the site issues, signed naming its clax under a key only
Clax's servers hold (the instance and the clax's own server), never a page,
good for 10 minutes and kept in an HttpOnly cookie of the site; only its
SHA-256 travels, as `state`. A browser's handshakes at a site share its state
while more than half its life is left, and the next handshake after that
sets a new one. A frame's handshake gets it
from the site's `/_clax/session/start`, which posts the hash to the shell; a
tab's, from the site's redirect to `/site-signin`. The site spends the code
first, whatever follows, and sets the pass as an HttpOnly cookie only when its
state cookie holds a secret it signed for this clax within the last 10 minutes
whose SHA-256 is `state`. Any refusal redirects to an address holding no code
or state, which sends the browser to sign in; an address without both a code
and a state is redirected without spending either, and a failure to reach the
shell object is answered with an error, never a document. Whoever reads a
code's address first spends it: a code read by someone else fails for its
browser, which signs in again.

Known limit: a handshake that starts once a browser's state has less than
half its life left replaces the state, so another handshake of that browser
still on its way to `/_clax/session` fails and signs in again.

Known limit: an artifact whose content security policy is `unrestricted` can
register a service worker that impersonates the start page and intercepts the
navigation to the code, so its author can redeem the viewer's pass elsewhere,
good until the hard limit or a generation raise.

## Rules

1. **Generation.** The shell object raises its clax's generation, in the
   transaction that changes its record, whenever someone loses access or
   has it lowered. It keeps the number in storage.
2. **Serving.** The app object serves a request whose pass verifies, names
   its clax, carries a generation no smaller than the largest it has seen,
   was proved within the limits below, and whose session has neither expired
   nor ended as far as it knows. A session that expires owes no notice: its
   passes carry the time. It serves a request with no pass
   only while the site is open to the world. While it is open, a request
   whose pass is refused, for whatever reason and after any renewal rule 11
   gives it, is an anonymous visitor's: served as one, with nothing of the
   pass's person or level. A socket whose pass is refused is closed; the
   page's next one is a visitor's. A request waiting on a renewal no shell
   object answers is a visitor's the same way.
3. **Largest wins.** The app object takes a generation only if it is larger
   than its own, and keeps it in storage before it answers. The
   open-to-the-world fact travels with the generation that set it; closing
   the site raises the generation, and opening it does too, so that the two
   facts have one order. An app object with no generation in storage (new, or
   its storage erased) serves nothing and ignores generations sent to it: it
   asks its shell object for the current one and takes only the answer to its
   own question.
4. **Answering a change.** The shell object answers a change that takes
   access away only once its app object has kept the new generation, or
   answers with the generation its app object has not kept yet. The
   unconfirmed number is sent again from its alarm (on a local daemon, at
   the clax's next change and at the daemon's start) until it is taken. The
   instance's answer to every change of a share, the link, the listing or
   the world carries `confirmed`: false only for a change that took access
   away whose generation the app object has not kept.
5. **Issuing and renewing.** The shell object issues or renews a pass only
   for someone its record admits, and never for a session it was told has
   ended. A pass proved longer ago than the re-proof limit is not renewed:
   a fresh ticket gets a new pass. A renewal keeps the old `proved`.
6. **First pass.** Before a shell object hands a session its first pass, the
   instance has recorded "this session has a pass at this clax". The
   instance refuses to record it for an ended session, and no pass is
   issued then. The shell object hands the pass out only while the ticket it
   was asked with is still alive, checked when the instance's answer arrives.
   Where the clax's own server serves its site, the instance also admits the
   holder there and sends their rows to its copy before the pass is issued,
   so the levels and rights read there are current.
7. **Ending a session.** The instance marks the session ended, stops its
   tickets, and owes a notice to every clax recorded under rule 6, all in
   one transaction. A shell object that takes the notice remembers the
   session as ended and tells its app object, again from its alarm (on a
   local daemon, at the clax's next change and at the daemon's start) until
   the app object says it has kept it. The app object keeps the session's
   ID, even before it has a generation, until more than the hard limit has
   passed since the shell object took the notice (the time the instance sent
   it). It refuses the session's passes and
   closes its sockets.
   It raises no generation: a sign-out touches no other session, of that
   person or of anyone else. An app object that asks for the generation
   (rule 3) is told the ended sessions with it.
8. **Changing a person.** Removing a person, or changing their rights either
   way, owes a notice carrying that person's revision and rights to each clax
   shared with them by name and each where rule 6 recorded a live session of
   theirs. A ticket and rule 6's answer carry the same two, so a shell object
   that was never owed a notice still learns them. A shell
   object ignores a revision no larger than the one it holds.
9. **Notices** are kept until taken, and sent again after a failure. Each can
   arrive late, twice or out of order. A route that owes notices (a sign-out,
   the local daemon's ending of the owner's browser sessions, removing a
   person, a change of rights) sends them before it answers; what is not taken
   stays owed.
10. **Sockets.** The app object closes a socket whose pass it would no longer
    serve: when it learns the pass's session ended, when the session expires,
    and when the hard limit passes. When it takes a larger generation it
    renews each socket's pass in place (rule 11), and neither sends to the
    socket nor takes from it until the answer: a renewed one goes on, and a
    refused one is closed, unless it was asked at a smaller generation than
    the app object now holds; then it asks again at that one.
    A socket is held from the moment its app object takes the larger
    generation, before the renewal is asked.
    While held, the local daemon stops reading the socket; on the Worker what
    the page sends waits in the object's storage, up to 1 MiB, and is handed
    over in order if the socket goes on. A held socket is checked again at
    the next event after each change to its site's access and at every
    ask-again interval, and closes 1013 once held for the give-up limit or
    past 1 MiB, for the page to connect again. A socket whose pass is past
    the hard limit, or whose renewal is refused while its pass is past the
    re-proof limit, closes 4401; the page's room script connects once more,
    with the pass its browser holds then, and a framed page's, if that one
    is refused too, connects once more after its shell's next hand-off
    lands. The app object's alarm closes a socket at its session's expiry
    and at the hard limit, with no other event, and each message a socket
    carries is judged against both too, so an alarm that rings late lets
    nothing through.
    The pass a socket lives by is kept on the socket itself, so an app object
    that wakes with sockets open and its memory gone holds each one whose
    generation is older than the stored one, and asks again. It sets its alarm
    while any is held.
11. **Who starts a renewal or a re-proof.** A change to one person's access
    must not interrupt the others, so a pass refused only for a smaller
    generation is renewed in place: the app object asks its own shell object
    to renew it by rule 5, answers the request with the renewed pass's
    authority, and hands the browser the new pass. Whoever lost access is
    refused by that renewal. It has one
    ask at a time for a given pass and generation, and asks again every
    ask-again interval while a socket waits on it; for requests alone it
    stops asking at the give-up limit, a request whose ask goes unanswered is
    a visitor's (rule 2), and the next request asks again.
    Past the re-proof limit, or once the pass's session expiry has passed, a
    ticket is needed. A page framed by the shell: the shell runs the hand-off
    again in a hidden frame of the same site, whose cookie lands in the
    content frame's, every 50 minutes while a content frame is live; at once
    when the page is visible or online again with its pass made more than 50
    minutes ago by the wall clock (timers stop while the computer sleeps);
    and once when the frame reports it lost its cookie after having one (its
    first request to the site refused, or the site's answer to its
    navigation that no cookie came), at most once per 10 minutes for such
    reports. A page load, in a frame or a tab of its own: the app object
    answers it with a redirect by way of the instance's origin, as a first
    visit is; on a site open to the world, a page load whose pass is refused
    for any other reason is a visitor's (rule 2).
    Access given or raised raises no generation, so a request that needs a
    higher level than its pass carries has the pass renewed in place the same
    way, and is refused if the renewed pass is still below the level the
    request needs. The app object then asks again for that pass only after
    the level wait.
    A pass past the re-proof limit whose generation is current is served until
    the hard limit, for requests that are not page loads.
12. **A newer pass on an open socket.** A socket takes a newer pass from an
    answered renewal: each socket living by the asked pass lives by the
    renewed one from then on, and is checked by it at every later check. It
    takes one from its browser too: a pass of the same session (or a link
    pass, for a link pass's socket), no older than its own, that the app
    object serves now. A visitor's socket takes none; its page connects
    again. Not built yet: a socket taking a pass from its browser.

13. **Taking a maker down.** Removing a person also takes down every clax they
    made, and reinstating them brings those back. Each owes a notice, with the
    person's revision, to every clax the person made. The shell object then
    admits no one, or admits by its record again, and raises its generation
    either way. It keeps this notice's revision apart from rule 8's, since one
    removal can owe the same clax both.

## The record during and after the move

The instance keeps its own rows of a clax's access as a replica, written only
from its shell object's answer, before the change is answered. Its gallery,
agents' reads and git tokens go on reading them. The
shell object raises a record version with every change, those that raise no
generation included; the replica takes only a larger version. The shell
object sends its record again from its alarm (on a local daemon, at the
clax's next change and at the daemon's start) until the instance has kept it.
Neither the replica nor the instance decides a request to a clax's site.

The instance moves a clax's record to its shell object before it sends the
clax's server any whole copy, and when that server's shell object holds no
record (an app object's first question included), so a site open to the
world serves visitors as soon as that question is answered. The move confirms
the record's version at once, so the shell object owes the instance nothing
for it.

## Limits

| Limit | Value |
|---|---|
| A ticket's life | 5 minutes |
| Re-proof: the age of `proved` past which a renewal needs a ticket | 1 hour |
| Hard limit: the age of `proved` past which no pass is served | 24 hours |
| A code's life (hand-off) | 60 seconds |
| A state secret's life (hand-off) | 10 minutes |
| A framed page's background hand-off | every 50 minutes |
| Ask-again interval: a renewal or generation unanswered | 5 seconds |
| Give-up limit: a held socket closes; a renewal no socket waits on is no longer asked | 60 seconds |
| Level wait: before a pass too low for a request is renewed again | 30 seconds |
| A framed page's background hand-off gives up | 30 seconds |

The hard limit covers a tab of its own that never loads a page: such a tab
cannot re-prove, and is refused after 24 hours until it reloads. The page
runtime is to tell the person before that, rather than let requests fail
silently; not built yet: today a refused request tells the page to reload.
Access itself has no limit: a lapsed pass takes nothing from the record.

## Invariants

1. Once a change that takes access away is answered as confirmed, no request
   with a pass issued before it is served.
2. Once a session ends, no pass of it is served when its `proved` is older
   than the hard limit, whatever notices were lost; and none is renewed past
   the re-proof limit.
3. A notice taken twice, late or out of order changes nothing that its first,
   timely delivery would not have.
4. No request to a clax's site makes the instance do work, other than a
   first pass (rule 6) and a ticket.
5. Once faults stop, everyone the record admits can get a pass and be
   served, and everyone it does not is refused.

## Checked by a model

`antithesis/access-model` searches short schedules of these rules, with
messages dropped, delayed, repeated and reordered, crashes, an app object's
storage erased, and an app object hibernating with its sockets open. Each
search runs every schedule of a scenario breadth first to a depth, then
stops the faults and checks that everyone the record admits is served;
seeded random walks run longer schedules of every action. It checks the five
invariants and, after each step or once the faults stop, what the rules
promise besides: a sign-out touches no other session; an app object that took
a session's end serves no pass of it; no pass is served at or after its
session's expiry; a pass renewed in place is one the record admits; an
admitted person whose pass is within the re-proof limit is served without a
re-proof, a write at Edit included; the replica comes to equal the record; no
socket waits for ever, none of an admitted person closes for another's
change or on a refusal answering an older generation's ask; a socket takes no
older pass and none of another session; a refused pass on an open site is a
visitor's.

It models, and searches:

- The hand-off: each pass a shell object issues for a browser is held under a
  single-use code that lives a minute, bound to the state in the browser's
  cookie at the site (shared while more than half its life is left, ten
  minutes long), and redeemed as the browser follows the code's address.
  Every browser may read every code's address, with its state's SHA-256, and
  present it with its own state cookie. A code's pass lands only in the
  browser whose hand-off it was, and no code is set twice or past its life.
- Held sockets: held from the larger generation until the renewal is
  answered, since-when kept on the socket; the alarm closes one held for the
  give-up limit 1013, and the page connects again.
- 4401 `reproof`: a socket whose renewal is refused past the re-proof limit,
  or past the hard limit, closes 4401 and the page connects once more with
  the pass its browser holds; a framed page's background re-proof every 50
  minutes and on a lost cookie (at most once per 10 minutes).
- The alarms at a socket's session expiry and the hard limit, which may ring
  late.

Its tests keep each breach it found, with its shortest schedule: the four
of the first draft (no answer to an erased app object, rule 3; a first pass
handed out late, rule 6; a repeated sign-out notice, rule 7; a person's
rights that never reached a shell object, rule 8), and those of earlier
wordings of rules 10, 11 and 13 and the replica (`tests/holes.rs`). Two of the
rules above came from searching the parts listed: a socket judged by the time
only when its alarm rings carries a message after its session expired, when
the alarm rings late; and a framed page whose background hand-off was lost,
whose one reconnect after 4401 is then refused, keeps no room once the faults
stop though its holder is admitted, unless its room script connects again
after its shell's next hand-off. As written, none of the rules breaks within
the bounds. That is a search, not a proof.

It does not model: the 1 MiB a held socket keeps on the Worker; the
wake-and-online re-proof, the background hand-off's own 30-second give-up and
the level wait's length (it asks again at the next alarm); a code redeemed
by a service worker the artifact registers (the known limit above); times
finer than a minute, so two handshakes racing across a state's half-life;
more than one clax, more than one instance, or the Worker's scheduling of an
object's requests (a socket's check waiting on its shell object while the
object takes other events); the routes outside the rules below; and rule 12's
newer pass from the browser as anything but the rule states it.

## Decisions

The owner decided these on 2026-12-17:

- The three limits above.
- The instance records a session's first pass at a clax before the pass is
  handed out. A first visit waits for the instance once; in return, a
  sign-out finds every clax the session has a pass for.
- 24 hours is the longest a pass outlives a revocation whose notices all fail,
  in a framed page as in a tab of its own.
- Signing out affects only the session that signed out. No one else's pass is
  refused and no one else's socket closes.
- The gallery and inbox are built from a summary each shell object sends, and
  may lag a share. The share itself works at once.

## Callers and routes outside the rules

These keep what they do today.

- **The local daemon's owner** has a session of the daemon's own, and gets a
  ticket for it as a hosted session does: the same rules follow.
- **Tokens** (the owner's, an agent's) carry no session and get no pass. A
  token on a clax's site is answered as it is today.
- **Requests a clax hands to the instance** (an asset uploaded or deleted, a
  draft's file, a holder's read of its artifact) are still handed over, with
  the authority the app object served the request on, and the instance checks
  that caller against its replica. Invariant 4 does not count them until the
  two questions below are decided.
- **A clax's server telling the instance** what its documents changed, its
  one pull of a copy when it has none, and the one move of a record its shell
  object lacks: invariant 4 does not count them either.
- **The app host's room socket** is on the instance's origin and stays the
  instance's to decide.

## Not decided here

- Where drafts live once the shell object exists.
- What a page's read of its own artifact returns to a holder: today the
  answer names the agents at work, which only the instance knows.
- Folding `AppDataDo` into the app object, and reading versions from the
  clax's repository. Both follow this work.
