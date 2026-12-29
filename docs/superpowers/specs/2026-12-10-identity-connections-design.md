# Identity: first-party accounts, pluggable connections

Status: built, 2026-12-14.

A hosted Clax signs people in through setup, invites, sign-in links, guest
naming, the device flow, and GitHub OAuth. Before this design GitHub was
the only external identity, built into the store (`github_identities`,
migration 31), config (`[hosted] owner_github`), audit
(`SignInVia::GitHub`), the wire (`/api/hosted/me` `"github": bool`) and the
web shell (`web/shell/src/hosted/SignIn.svelte`).

This design makes the account (the `viewers` row) Clax's own, and turns
every external identity provider into a **connection** that attaches
**identities** to accounts. GitHub is the first connection, unchanged in
behavior. Bluesky (AT Protocol OAuth) is the second. Another provider
plugs in as a further `Connection` and a further `Protocol`.

The native daemon and the Worker run the same `clax-store`, `clax-http` and
`clax-server` code (`crates/clax-worker/src/instance.rs` only wires env),
so everything here is written once.

## Principles

- **P1 · Clax owns the account.** Rights, roles, shares, sessions and audit
  name the account. No code outside the connections and the identity store
  knows which connection someone used.
- **P2 · An identity is `(connection, subject)`.** Never an email, a handle,
  or an issuer URL. Handles are display text and lookup hints.
- **P3 · Only verified identities reach the store.** A connection turns a
  provider callback into a `VerifiedIdentity`; the store's sign-in API
  accepts nothing else.
- **P4 · The sign-in decision is one pure function,** `decide`, over the
  identity lookup and the owner designation. It is tested as a table and
  applied in one transaction.
- **P5 · An identity moves only to the owner.** It attaches to an account
  at creation, or to the owner's account at the owner's first sign-in with
  it, and stays there. As GitHub's sign-in did before this design, an
  identity the owner designation names moves to the owner's account from
  any account that held it (blocked or not), unless the owner already has
  another identity on that connection. The same person is both, so that
  account is folded into the owner's in the sign-in's transaction (see
  "The former account").
- **P6 · Connections confer no rights.** A new account starts at the
  instance's member rights whatever the connection.

## Model

- **Account**: the `viewers` row (unchanged table; "account" is the name in
  docs and new APIs).
- **Connection**: configuration, not a table. A stable ID (`github`,
  `bluesky`), a protocol (`github`, `atproto`), and its secrets from the
  environment.
- **Identity**: a row of `identities`, keyed by `(connection, subject)`,
  pointing at one account. It has its own ULID.
- **Subject**: chosen per protocol, opaque text: GitHub's numeric user ID;
  atproto's DID. The key is the connection, not the issuer: a Bluesky
  account that moves to another PDS changes authorization server but keeps
  its DID.

Sign-up is free through every connection, as through GitHub before this
design: a new identity's first sign-in makes a member's account for it,
named after it. Revoking a person blocks their identities; reinstating
them unblocks them.

### Invariants

- **I1** An identity belongs to exactly one account, and moves only to the
  owner's (P5).
- **I2** `subject` never changes; handle, name and avatar refresh at each
  sign-in.
- **I3** Rights come from the account.

### Schema (`IDENTITIES_MIGRATION`)

```sql
CREATE TABLE identities (
  id           TEXT PRIMARY KEY,           -- ULID
  account_id   TEXT NOT NULL,              -- viewers.id; no FK, as github_identities had none
  connection   TEXT NOT NULL,
  protocol     TEXT NOT NULL,              -- as made; no CHECK, so a protocol needs no rebuild
  subject      TEXT NOT NULL,
  handle       TEXT,                       -- as the provider writes it
  display_name TEXT,
  avatar_url   TEXT,
  created_at   TEXT NOT NULL,
  last_used_at TEXT,
  blocked_at   TEXT,
  UNIQUE (connection, subject)
);
CREATE UNIQUE INDEX identities_of_account ON identities(account_id, connection);
CREATE INDEX identities_by_handle  ON identities(connection, lower(handle));
-- github_identities rows copied (connection 'github', protocol 'github',
-- subject = CAST(github_id AS TEXT), handle = login, last_used_at =
-- signed_in_at), ULIDs minted by the migration's Rust step; then
-- github_identities dropped.
```

Shares and queue invites to a GitHub login keep their `github_login`
columns and bind at that login's GitHub sign-in, matched without case
against `identities.handle`, as they bound against `github_identities`.

### Store surface (`crates/clax-store/src/identities.rs`, replacing `github.rs`)

```rust
pub enum Protocol { GitHub, Atproto }
pub struct VerifiedIdentity { /* connection, protocol, subject, handle,
    display_name, avatar_url */ }
    // built only by a connection's finish(), after protocol verification
pub struct OwnerDesignation { connection: String, handle: String }  // OwnerDesignation::github(login)
pub enum Decision { SignIn(String), Attach(String), Create, Refuse(Reason) }

fn decide(id: &VerifiedIdentity, found: Option<&IdentityRow>,
          owner: Option<(&OwnerDesignation, &OwnerState)>) -> Decision;
impl Store {
    fn sign_in_identity(&self, ctx, id: &VerifiedIdentity,
                        owner: Option<&OwnerDesignation>)
        -> Result<(SignedIn, Decision)>;          // lookup → decide → apply, one transaction;
                                                  // SignedIn.folded: the account folded into the owner's
}
```

`decide` rows (the test table):

| known | blocked | owner | decision |
|---|---|---|---|
| any | any | designation matches, owner has no identity on this connection | Attach(owner), moving a known identity (+ setup when needed) |
| any | any | designation matches, owner bound to this subject | SignIn(owner) |
| any | any | designation matches, owner bound to another subject here | Refuse(not owner) |
| yes | no (or on the owner's account) | – | SignIn(account) |
| yes | yes (or account revoked) | – | Refuse(blocked) |
| no | – | – | Create(member) |

**The former account.** When Attach moves an identity from another
account, that account, blocked or not, is folded into the owner's:

- What the person made and held is the owner's: artifacts, comments,
  shares, private documents, queues and queue memberships (the higher role
  where the owner is a member too), inbox and usage.
- Its credentials do not become the owner's. Its browser sessions and
  sign-in links are forgotten, its agents' grants and unused invites
  revoked, its live ClaxBot runs asked to stop, and its own model key,
  sealed to the account, cleared. The person signs in again, or connects
  an agent again, as the owner.
- What was set for it (its admin role, flags, credit lift and web choice)
  goes: the owner's own hold.
- Its other identities move with it, unblocked. One of a connection the
  owner already has an identity on is unlinked, the owner's kept; its next
  sign-in makes a new member's account, as any unknown identity's does.
- The account is gone, and its public ID names no one. The fold is
  recorded as `viewer.claim`, and `session.start` carries
  `folded_account`, with `unlinked_connections` when an identity was
  unlinked. The next sign-in finds nothing to fold.

The owner's account is renamed after their identity at each sign-in, as
GitHub's sign-in did. Refusals keep GitHub's codes on GitHub
(`github_blocked`, `github_not_owner`) and are `identity_blocked` and
`identity_not_owner` on another connection. `SignInVia::GitHub` becomes
`SignInVia::Connection(id)`; its audit `via` is the connection ID, so
GitHub's stays `"github"`. `session.start` carries `connection`, and
GitHub's `github_login` or another connection's `handle`.

## Connections (`clax-http`, routes in `clax-server`)

```rust
trait Connection {
    fn id(&self) -> &str;
    fn protocol(&self) -> Protocol;
    fn label(&self) -> &str;            // "GitHub", "Bluesky"
    fn needs_handle(&self) -> bool;     // Bluesky: the sign-in form asks for one
    // start: the redirect and the flow state; finish: VerifiedIdentity
}
```

Routes: `GET /auth/{connection}[?next=<path>][&hint=<handle>]`,
`GET /auth/{connection}/callback`. `/auth/github` and
`/auth/github/callback` keep working (connection ID `github`).

The flow cookie, one per connection, carries `next`, the connection's own
state (GitHub's `state` and PKCE verifier; atproto's sealed flow), and an
expiry, MACed with a key derived from the daemon token. State that holds
key material (atproto's DPoP key) is encrypted (AEAD) before it reaches the
cookie.

Wire: `/api/hosted/me` gains `connections: [{id, protocol, label,
needs_handle}]` and keeps `github`. An empty `connections` list means no
connection sign-in is offered. The server lowercases handle hints but never
DIDs.

Config: `[hosted]` keeps `github_client_id`, `github_client_secret_env`
and `owner_github` (the owner's GitHub login). `[hosted.bluesky] enabled`
turns Bluesky on. The Worker reads the same through env (`OWNER_GITHUB`,
`BLUESKY`) in `crates/clax-worker/src/instance.rs`, and `deploy.mjs`
passes them (`--owner-github`, `--bluesky`).

## Bluesky (connection `bluesky`, protocol `atproto`)

Scope `atproto` only: login proves the DID; Clax keeps no tokens.

1. The sign-in form takes a handle, a DID, or nothing (start at
   `https://bsky.social`).
2. Handle → DID: DNS TXT `_atproto.<handle>` via DNS-over-HTTPS (the Worker
   has no DNS), else `https://<handle>/.well-known/atproto-did`.
3. DID → document: `did:plc` via `https://plc.directory/<did>`, `did:web`
   via `https://<host>/.well-known/did.json`; take the PDS endpoint; the
   document's `alsoKnownAs` must claim the handle (else sign in by DID and
   show no handle).
4. PDS `/.well-known/oauth-protected-resource` → authorization server →
   its `/.well-known/oauth-authorization-server` metadata.
5. PAR with PKCE S256, `state`, `login_hint`, and a DPoP proof (ES256, a
   fresh key per flow); retry once on `use_dpop_nonce`.
6. Redirect to the authorization endpoint with the `request_uri`.
7. Callback: check `state` and `iss`; exchange the code (DPoP); read `sub`.
8. **Verify authority**: `sub` equals the DID from step 2 when there was
   one, and re-resolving `sub` leads to a PDS whose authorization server is
   the `iss` used. Only then is a `VerifiedIdentity` made.
9. Discard the tokens; fetch the public profile
   (`app.bsky.actor.getProfile` on `https://public.api.bsky.app`) for name
   and avatar.

The client is **public**: `client_id` is
`<public_origin>/oauth/client-metadata.json`, served by the daemon with
only what AT Protocol OAuth requires (`client_id`, `redirect_uris`,
`scope: "atproto"`, `grant_types`, `response_types`,
`token_endpoint_auth_method: "none"`, `dpop_bound_access_tokens: true`).
Local development uses atproto's loopback client ID
(`http://localhost?redirect_uri=…&scope=atproto`), which returns the
browser to `127.0.0.1`; the callback there sends it on to `localhost`,
where the sign-in started and ends.

Every fetch to a host named by a handle, DID document or metadata goes
through one resolver with a timeout, a size cap read no further than the
cap, no redirects (a 3xx is an error, natively and on the Worker alike),
and a guard refusing literal private, loopback and link-local addresses
(and, natively, hosts resolving to them). The native transport is
`NetFetch` (`clax_http::net::Net::fetch_once`); the Worker's is its own,
over its global `fetch` with `redirect: "manual"`
(`crates/clax-worker/src/atproto_fetch.rs`). No configuration changes
where the resolver reaches or lets it reach `http` or private hosts: only
a test builds such a connection in code. A start that resolves
a handle draws on the client's sign-in budget. DPoP and AEAD use `ring`.

Tests use a fake PDS/authorization server; negative cases: an `iss` that is
not the DID's authorization server, a `sub` that differs from the resolved
DID, a handle the DID document does not claim, a replayed `state`, one
nonce retry, a `did:web` on a private address.

## Decisions

1. The identity model lands with GitHub ported and no change in GitHub's
   behavior.
2. Sign-up is free through every connection, as through GitHub before this
   design (the owner's decision, 2026-12-14).
3. Bluesky is a public atproto client: any PDS, through the guarded
   resolver.
4. Login only: no stored tokens.
5. The owner is designated by GitHub login (`owner_github`), as before.
6. The `viewers` table keeps its name; docs and new APIs say "account".
7. `identities` keeps no `issuer` and no `claims_json`. The key is the
   connection and subject (P2); an issuer recorded "as last seen" and the
   provider's raw claims would be data nothing reads, and an atproto
   account's issuer (its PDS's authorization server) may change while its
   DID does not.
8. A session records the account, not the identity it signed in with
   (`browser_sessions` gains no `identity_id`): rights, revocation and
   audit name the account (P1), as they did with GitHub. `session.start`
   carries the connection and handle for the audit trail.
9. Handles are stored as the provider cases them, not lowercased:
   People and names show the handle as the person writes it. Every lookup
   by handle compares without case (`lower(handle)`, indexed by
   `identities_by_handle`), and so does the owner designation. Only a
   sign-in hint is lowercased, since a handle typed in the form is only
   a lookup key.
