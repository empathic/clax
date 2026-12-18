# Access lives with the clax: passes, tickets and generations

Status: approved to build, 2026-12-17; built, and stated here as built. This
is the protocol that replaces the copy of each clax's access the instance
pushes to its object (`crates/clax-http/src/site_host.rs`).

## Parts

- **Instance** (one Durable Object): people, sign-in sessions, agents, the
  gallery and inbox. The authority for whether a session is live.
- **Shell object** (one per clax): the clax's access record (shares, link,
  open to the world). It decides every change to it and issues passes.
- **App object** (one per clax): serves `<ID>.clax.run`. It keeps three
  facts about access: the largest generation it has seen, whether the site is
  open to the world, and the sessions that ended within the hard limit. It
  keeps no access list.
- **Worker**: routes; keeps no state.

## Credentials

- **Session cookie**: long-lived, read by the instance alone.
- **Ticket**: signed by the instance for one live session: session, person,
  issue time, and when the session itself expires. Lives 5 minutes. The instance issues none for an ended session.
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

A pass never appears in an address, in a response body a page can read, or in
a message. The instance gets the pass (rules 5 and 6, or a link pass) and has
the clax's shell object hold it under the SHA-256 of a random code that is
single-use, lives 60 seconds and is bound to the browser's state. The browser
is given the code alone and sent to `<site>/_clax/session?code=&state=&next=`:
a framed page by the shell, which navigates its frame there; a tab of its own
by `/site-signin` on the instance's origin, which redirects there.

The state is a secret the site issues, signed for its clax under a key only
the site's server holds, good for 10 minutes and kept in an HttpOnly cookie of
the site; only its SHA-256 travels, as `state`. A frame's handshake gets it
from the site's `/_clax/session/start`, which posts the hash to the shell; a
tab's, from the site's redirect to `/site-signin`. The site spends the code
first, whatever follows, and sets the pass as an HttpOnly cookie only when its
state cookie holds a secret it signed for this clax within the last 10 minutes
whose SHA-256 is `state`. Any failure redirects to an address holding no code
or state, which sends the browser to sign in.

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
   answers that the change is kept and the site has not confirmed it. The
   unconfirmed number is sent again from its alarm until it is taken. Every
   answer to a change of a share, the link, the listing or the world says
   which (`confirmed`).
5. **Issuing and renewing.** The shell object issues or renews a pass only
   for someone its record admits, and never for a session it was told has
   ended. A renewal of a pass proved longer ago than the re-proof limit
   needs a fresh ticket. A renewal without one keeps the old `proved`.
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
   session as ended and tells its app object, again from its alarm until the
   app object says it has kept it. The app object keeps the session's ID, even
   before it has a generation, until more than the hard limit has passed since
   the shell object learned of the end. It refuses the session's passes and
   closes its sockets.
   It raises no generation: a sign-out touches no other session, of that
   person or of anyone else. An app object that asks for the generation
   (rule 3) is told the ended sessions with it.
8. **Changing a person.** Removing a person, or changing their rights either
   way, owes a notice carrying that person's revision and rights to each clax
   the gallery says they can see and each where rule 6 recorded a session of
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
    While held, the local daemon stops reading the socket; on the Worker what
    the page sends waits in the object's storage, up to 1 MiB, and is handed
    over in order if the socket goes on. A held socket is checked again at
    each change to its site's access and at every ask-again interval, and
    closes 1013 if still held past the give-up limit or past 1 MiB, for the
    page to connect again. A socket refused only because its pass is past the
    re-proof limit with no ticket, or past the hard limit, closes 4401; the
    page's room script connects once more, with the pass its browser holds
    then. The app object's alarm closes a socket at its session's expiry and
    at the hard limit, with no other event.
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
    ask at a time for a given pass and generation, and asks again if no answer
    comes.
    Past the re-proof limit, or once the pass's session expiry has passed, a
    ticket is needed. A page framed by the shell: the shell runs the hand-off
    again in a hidden frame of the same site, whose cookie lands in the
    content frame's, every 50 minutes while a content frame is live, and once
    when the frame reports it lost its cookie after having one, at most once
    per 10 minutes for such reports. A tab of its own: the
    app object answers a page load with a redirect by way of the instance's
    origin, as a first visit is.
    Access given or raised raises no generation, so a request that needs a
    higher level than its pass carries has the pass renewed in place the same
    way, and is refused if the renewed pass is no higher. The app object then
    asks again for that pass only after a short wait.
    A pass past the re-proof limit whose generation is current is served until
    the hard limit, for requests that are not page loads.
12. **A newer pass on an open socket.** A socket takes a newer pass only from
    an answered renewal: each socket living by the asked pass lives by the
    renewed one from then on. A newer pass the browser holds reaches a socket
    only when the page connects again.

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
object sends its record again from its alarm until the instance has kept it.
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
| Give-up limit: a held socket closes | 60 seconds |

The hard limit covers a tab of its own that never loads a page: such a tab
cannot re-prove, and is refused after 24 hours until it reloads. The page
runtime tells the person before that, rather than let requests fail silently.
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
messages dropped, delayed, repeated and reordered, crashes, and an app
object's storage erased. Its tests keep the four breaches the first draft
had, each with its shortest schedule: no answer to an erased app object
(rule 3), a first pass handed out late (rule 6), a repeated sign-out notice
(rule 7) and a person's rights that never reached a shell object (rule 8).
With those four closed it finds none within its bounds. That is a search, not
a proof.

The model covers a session's expiry, link passes, rules 11 to 13 and the
replica. Earlier wordings of these broke there too, each pinned with its
shortest schedule in `tests/holes.rs`: a lost renewal ask never made again
(rule 11), a change that closed everyone's sockets (rule 10), an open site
that stayed closed after its maker was reinstated (rule 13), a takedown
ignored for sharing rule 8's revision (rule 13), and a replica that kept an
older answer or missed a lost one. The rules above close all of them. All
were searched as they now stand, rule 10's sockets renewed in place, an
app object waking from hibernation, rule 2's refused pass served as a
visitor's and rule 11's raised level included. The last breach found
was in rule 10: a socket closed by a refusal that answered an ask made at an
older generation, after its holder was let back in. The rule above closes it
(in the model, `proposed()`, which every search runs on), and none broke
within the bounds.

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
- **The app host's room socket** is on the instance's origin and stays the
  instance's to decide.

## Not decided here

- Where drafts live once the shell object exists.
- What a page's read of its own artifact returns to a holder: today the
  answer names the agents at work, which only the instance knows.
- Folding `AppDataDo` into the app object, and reading versions from the
  clax's repository. Both follow this work.
