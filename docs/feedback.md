# Bug reports from your app to your agents

This guide is for a product that wants its users to report problems from
inside the app and have agents fix them. The user points at what is
wrong, Clax files the report into a **report queue** with a screenshot and
what the browser knew, an agent claims it and proposes a fix, and the user
says whether the fix works. Nothing here is specific to a framework: any
web app with a backend of its own can do it, whatever it is built with.

clax.dev does all of this for its own people, using only what this guide
describes. It is the worked example below
(`crates/clax-server/src/integrations/feedback.rs`).

The exact routes, fields, limits and error codes are in
[`docs/contract.md`](contract.md), "Report queue routes" and "Report queue
tools". This guide says how the parts fit together.

## The moving parts

```
 your page (browser)                your backend                 Clax instance
 ───────────────────                ────────────                 ─────────────
 <script src=".../_clax/overlay.js">
 Clax.overlay({instance, queue,
   auth, context, ...})
   │  auth(publicKey) ──────────────▶ POST /your/clax-token
   │                                  (your sign-in decides
   │                                   who may report)
   │                                  ServiceClient.mintReporterToken
   │                                    ─────────────────────────────▶ POST /api/queues/<qid>/reporter-tokens
   │                                                                   (signed with the service grant's key)
   │  ◀──────────────────────────────── {token, expires_at} ◀──────────
   │
   │  file / verify / reopen, signed with the browser's own key ──────▶ /api/queues/<qid>/reporter/...
   │                                                                     │
   │                                                                     ▼
   │                                       triage people: /queues/<qid> in Clax
   │                                       agents: queue_* MCP tools, clax queue ...
```

- **The queue** lives on a Clax instance (clax.dev, or one you host). Its
  admin creates it on the Queues page (`/queues`), names the origins your
  pages are served from, and chooses whether a reporter sees only their
  own reports or every report in the queue. The owner and the instance's
  administrators always may; other members may while Settings › Report
  queues ("Members may make report queues") is on, which it is by default
  on a Clax on your own machine and is not on a hosted one. The owner and
  administrators see every queue on the instance.
- **The service grant** is your backend's credential for the queue: a
  `cxq_` token and an Ed25519 private key, shown once when the admin makes
  it (Queues page, Manage, "Create service grant"). Keep it in your
  backend's secrets. It never goes to a browser.
- **The reporter token** (`cxr_…`) is what one user's browser files with.
  Your backend mints it for a user it has signed in, bound to a key the
  browser made and to your page's origin. The browser signs every request
  with that key, so a copied token is of no use on its own.
- **The overlay** is one script the instance serves to any origin. It
  draws the Report button, the capture modes, the composer and "Your
  reports", records recent errors, and talks to the reporter routes.
- **Triage** is the queue's members: people in the Clax UI, and their
  agents through the MCP tools or the CLI.

## 1. Make the queue and its service grant

On the instance, as the person who will administer the queue:

1. Queues, New queue. Give it a name, list your origins one per line
   (`https://app.example.com`, and `http://localhost:5173` for
   development if you want reports from there; a pattern covers preview
   deployments, below), and pick who reporters see
   ("Their own reports" is the usual choice).
2. Manage, add the people who triage (Members: find each by name among
   the people connected to the instance, and pick Triage or Admin; you,
   the queue's maker, are listed first as its admin), then "Create service
   grant". Copy the token and the private key into your backend's secrets,
   for example `CLAX_QUEUE`, `CLAX_QUEUE_TOKEN` and `CLAX_QUEUE_KEY`.
   They are shown once; make a new grant to rotate, then delete the old
   one.

The same steps as API calls are in `docs/prod.md`, "Feedback: clax.dev's
own report queue".

An agent setting this up for you cannot make the queue itself: it asks
you for one (the `queue_request` tool, or `clax queue create <name>
--origin <origin>…` run under a harness), naming the origins and why.
The request waits in your inbox and on the Queues page; Approve makes the
queue with you as its admin, and the agent receives its service grant
once, which it appends to the env file it names (`write_env`, `--write-env`)
as `CLAX_QUEUE`, `CLAX_QUEUE_TOKEN` and `CLAX_QUEUE_KEY`, keeping the
secret out of the conversation. A request you leave expires after an
hour. On a hosted Clax an agent with no plugin signs in with the device
flow asking for `scope: ["queue.request"]` (`docs/contract.md`, "Queue
requests"): its token can ask you for one queue and nothing else, and
ends once it takes that request's answer, or after an hour.

### Set up from one prompt

A coding agent with nothing of Clax installed (a shell, URL fetching and
npm) can do this whole guide from one prompt naming the instance's setup
page:

```
Set up Clax feedback for this app: https://<instance>/setup/feedback
```

`GET /setup/feedback` answers Markdown written for agents, with the
instance's origin filled in, and `/.well-known/clax` links to it
(`setup.feedback`). Its text is [`setup-feedback.md`](setup-feedback.md):
the steps in order, the exact calls of the scoped device sign-in and the
queue request (above), where the grant goes, and pointers into this
guide's recipes. The same steps are one command of the SDK package:

```
npx @empathic/clax-client-sdk setup --instance https://<instance> --name "<app>" \
  --origin https://app.example.com --origin "https://app-pr-*.fly.dev" [--write-env .env]
```

which prints the sign-in's link and code for you to approve, asks you for
the queue, waits (up to an hour) for your answer, and writes `CLAX_QUEUE`,
`CLAX_QUEUE_TOKEN` and `CLAX_QUEUE_KEY` to the env file (made owner-only
if new; lines of those names replaced), printing only that it wrote them.
A local daemon has no device sign-in: there an agent runs `clax queue
create` instead, as the page says.

### Preview deployments

A preview deployment per branch or pull request has an origin of its own
(`https://pathbase-pr-538.fly.dev`, `https://pathbase-pr-539.fly.dev`, …).
Three things let a preview take reports, show a fix to the person who
reported it, and take their verdict there, without any preview holding a
secret that reaches production.

**One pattern for every preview.** List one origin pattern for all of
them, `https://pathbase-pr-*.fly.dev`, beside your exact origins. A `*`
beside other characters stands for one or more letters, digits and `-`
within its label, never a `.`, so this pattern matches
`https://pathbase-pr-538.fly.dev` and not
`https://pathbase-pr-1.evil.fly.dev`, `https://pathbase-pr-.fly.dev` or
another scheme or port. A label that is only `*` stands for one or more
whole labels: `https://*.preview.example.com` matches
`https://pr-538.preview.example.com` and `https://a.b.preview.example.com`.
A pattern can be as broad as you want, up to `https://*` for every
`https` origin: it only widens the origins your backend may mint for, and
filing still needs a reporter token your backend minted for one exact
origin.

**A service grant limited to previews.** On the Queues page, **Manage,
Create service grant** with **Previews only** ticked makes a grant that
mints reporter tokens for the queue's patterns alone (`POST
/api/queues/<qid>/service-grants {name, origins: [<pattern>]}`). Give that
grant to your preview environments and keep the production grant for
production: a preview's secrets then mint nothing for your production
origin (403 `wrong_origin`). Each preview's backend mints for its own
exact origin (the page's, never the pattern), and the token is bound to
it: a page on another `fly.dev` name the pattern also matches cannot use
it. So take the origin from the deployment's own configuration, never
from the request: a token route that mints for whatever origin a caller
names would mint for that other page too.

**A fix ticket for each fix.** When an agent fixes a report in a pull
request, it proposes the fix with `preview: true` (`queue_fix`, or `clax
queue fix --preview`) and gets back the fix's ticket, `cxf_…`, once. It
sets it on that pull request's preview environment as
`CLAX_FIX_TICKET`. When the preview deploys, its backend attaches its own
origin to the fix:

```ts
import { ServiceClient } from "@empathic/clax-client-sdk/service";

// The preview grant, from the preview environment's secrets.
const service = new ServiceClient({ instance: "https://clax.example.com", queue: "<queue ID>", token: grant.token, privateKey: grant.private_key });
if (process.env.CLAX_FIX_TICKET) {
  // The deployment's own origin, from its configuration (here Fly's app name).
  await service.attachPreview({
    ticket: process.env.CLAX_FIX_TICKET,
    origin: `https://${process.env.FLY_APP_NAME}.fly.dev`,
    path: "/orders/7", // optional: where to check it
  });
}
```

Clax sets the fix's `verify_url` to that origin (and path), tells the
reporter a preview of the fix is ready (a comment on their report, which
their badge counts), and records `queue.preview`: "Preview <origin>
attached to fix <n> of report <ID>, ticket issued by <agent> for
<person>". The ticket can do nothing else: it reads no report, mints no
token, gives no verdict, and attaches only an origin one of the queue's
patterns matches, so a leaked ticket points one fix at one preview at
most. It ends after 14 days, or as soon as the fix has its verdict
(verified or rejected), whichever comes first; the agent's next fix of
the report gets a new ticket. Attaching again on a redeploy changes
nothing.

**The reporter checks it on the preview.** The overlay on a preview asks
Clax, with the reporter's own token, whether any of their reports has a
fix whose `verify_url` is on this origin (the token's, never one the page
names: `ReporterClient.previews()`). If one has, it shows "This preview
has a fix for your report" with **It's fixed**, **Still broken** and
**Add a note…**, the same verify, reopen and comment routes. A verdict
given on a preview counts: the report is verified, and triage sees the
origin it was verified on beside the verdict. The reporter must be the
same on both origins: `reporter_id` is your app's stable user ID, which a
preview signed in against the production identity provider keeps. A
preview with no sign-in has no reporter, and shows the banner to nobody.

`docs/contract.md` ("Report queue routes": Origins, Grants limited to
some origins, Fix tickets, Previews) has the whole rule.

## 2. The token route in your backend

Your backend adds one route that only signed-in users may call. It takes
the browser's public key and answers a reporter token for that user. This
is where you decide who may report: check your own session, plan, role or
feature flag, and refuse everyone else.

The `reporter_id` you give is how Clax tells your users apart (it decides
which reports a user sees in "Your reports"), so use a stable ID from your
own user table, never an email address. The optional `profile` (`name`,
`email`, `github`, `avatar_url`, each at most 256 bytes) is shown to
triage members with each report, and never to other reporters. A
`github` login lets a fixing agent ask the reporter to review its pull
request.

### Licences of the code you use

The SDK, the overlay and the bridge they are built from (`web/sdk`,
`web/overlay`, `overlay.d.ts` included, and `web/bridge`) are
LGPL-2.1-only, as the repository's `LICENSE` says, so the products that
use them may be under any license. The npm package,
`@empathic/clax-client-sdk`, is built from them alone and carries the
same license. The Rust path below depends on `clax-core` (for
`clax_core::sig`), which is GPL-2.0-only OR AGPL-3.0-only; a product that
does not accept those terms implements the signed request itself:
`docs/contract.md`, "Signed requests" and "Report queue routes", is the
whole contract, and any Ed25519 library signs the lines.

### TypeScript (Node 20 or later, Workers, Deno, Bun)

`ServiceClient` signs the request with WebCrypto, and retries as the
contract says (once on `stale_request` with the instance's clock, three
times on 429 `limit_reached` and 503 `busy`, after 1, 2 and 4 seconds).
Install the SDK package, which has no dependencies:

```
npm install @empathic/clax-client-sdk
```

Its `/service` entry is an ES module and, under the `require` condition,
a CommonJS file, so `require("@empathic/clax-client-sdk/service")` works
on any Node 20; the other entries are ES modules alone. A backend that
cannot take a dependency can copy `service.ts`, `client.ts`, `sign.ts` and
`types.ts` from `web/sdk/src` instead, and takes no updates that way.

```ts
import { ClaxError, ServiceClient } from "@empathic/clax-client-sdk/service";

const clax = new ServiceClient({
  instance: "https://clax.dev",          // the instance's base URL
  queue: process.env.CLAX_QUEUE!,        // the queue's ID
  token: process.env.CLAX_QUEUE_TOKEN!,  // the service grant's cxq_ token
  privateKey: process.env.CLAX_QUEUE_KEY!, // its private_key, as shown
});

// POST /clax-token {public_key}, behind your own sign-in.
app.post("/clax-token", async (req, res) => {
  const user = req.session.user;
  if (!user) return res.status(401).json({ error: "sign in first" });
  if (!user.flags.reportsProblems) return res.status(403).json({ error: "not for you" });
  const { public_key } = req.body;
  if (typeof public_key !== "string" || !public_key) return res.status(400).json({ error: "public_key" });
  try {
    const minted = await clax.mintReporterToken({
      reporter_id: user.id,
      origin: "https://app.example.com", // the page's exact origin, one the queue allows (not the instance)
      public_key,
    }, { name: user.name, github: user.githubLogin });
    res.set("cache-control", "no-store").json(minted); // {token, expires_at}
  } catch (e) {
    // The browser's key refused (the overlay makes a new one), or a limit
    // still reached after the client's retries: passed back with its code
    // (and the wait the instance asked for, if it named one). Anything
    // else is your grant's.
    if (e instanceof ClaxError && (e.code === "invalid_key" || e.code === "limit_reached")) {
      if (e.retryAfterS !== undefined) res.set("retry-after", String(e.retryAfterS));
      return res.status(e.status).json({ error: { code: e.code, message: e.message } });
    }
    console.error("clax mint", e);
    res.status(503).json({ error: { code: "feedback_unavailable", message: "reports are off for now" } });
  }
});
```

The end-to-end test's deployer site (`web/e2e/deployer-site/server.ts`) is
a complete backend of this shape in under 200 lines.

### Rust

The request is `POST /api/queues/<qid>/reporter-tokens` with
`Authorization: Clax-Queue <token>` and a `Clax-Signature` by the service
grant's key over the canonical lines that `docs/contract.md` ("Signed
requests") lists. Two addresses go into it and must not be confused:

- the **instance** (`https://clax.dev`, or your own Clax): the request is
  sent to it, and signed for its host;
- the **page origin** (`https://app.example.com`): where your overlay
  runs, an exact origin the queue lists or one of its patterns matches.
  It goes in the body, and the token is bound to it.

A Rust backend can depend on `clax-core` for `clax_core::sig` (the signer
the instance verifies with; GPL-2.0-only OR AGPL-3.0-only, see
"Licences of the code you use" above), or implement the lines with any
Ed25519 crate. clax.dev's own token route is written this way. Its backend half
uses only what an outside backend has (a queue ID, the grant's token and
key, and the public route). Here it is, quoted from
`crates/clax-server/src/integrations/feedback.rs`:

```rust
/// The request an integrator's backend sends to mint a reporter token for
/// `reporter_id`, bound to the browser's `public_key`, signed at `now`
/// (Unix seconds). It is signed for the instance's host (`i.instance`),
/// while its body names the page origin the token is for (`i.origin`).
pub fn mint_request(
    i: &FeedbackIntegration,
    now: i64,
    reporter_id: &str,
    public_key: &str,
    profile: Option<&Profile>,
) -> Result<Request<Body>, String> {
    let key = KeyPair::from_pkcs8(&i.grant_key_pkcs8)
        .map_err(|_| "the service grant's key is not an Ed25519 PKCS#8 key".to_string())?;
    let path = format!("/api/queues/{}/reporter-tokens", i.queue_id);
    let host = host_of(&i.instance)?;
    let body = serde_json::to_vec(&MintBody {
        reporter_id,
        origin: &i.origin,
        public_key,
        profile,
    })
    .expect("a mint body serialises");
    let nonce = sig::new_nonce();
    let signature = key
        .sign(&SignInput {
            method: "POST",
            path_and_query: &path,
            host: &host,
            t: now,
            nonce: &nonce,
            body_sha256: sha2::Sha256::digest(&body).into(),
            token_sha256: Some(clax_core::secret::sha256(&i.grant_token)),
            agent_headers_sha256: sig::no_agent_headers_sha256(),
        })
        .map_err(|e| format!("signing the request: {e}"))?
        .to_string();
    Request::builder()
        .method("POST")
        .uri(&path)
        .header(header::HOST, host)
        .header("authorization", format!("Clax-Queue {}", i.grant_token))
        .header("clax-signature", signature)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CONTENT_LENGTH, body.len())
        .body(Body::from(body))
        .map_err(|e| e.to_string())
}
```

`integration(queue_id, instance, origin, grant_json)` in the same file
reads the grant (`{token, private_key}`, the service-grant route's answer as
it is, the key as the Queues page shows it) and checks it once at start. `FeedbackIntegration` keeps the
queue ID, the grant, `instance` and `origin`. `host_of` is the URL's host
with its port, and `MintBody` is `{reporter_id, origin, public_key,
profile?}`.

clax.dev sends the request to its own router in process (`mint`), with
`instance` and `origin` both `https://clax.dev`. An outside backend copies
`mint_request`, `host_of` and `MintBody`, and sends the same request over
HTTP to the instance:

```rust
use clax_server::integrations::feedback::{integration, mint_request};

/// A reporter token for `reporter_id`, bound to the browser's
/// `public_key`, minted on the instance for pages of `page_origin`.
async fn mint_over_http(
    instance: &str,         // https://clax.dev
    queue_id: &str,
    page_origin: &str,      // https://app.example.com
    grant_json: &str,       // {"token": "cxq_…", "private_key": "…"}
    reporter_id: &str,
    public_key: &str,
    now_unix_seconds: i64,
) -> Result<serde_json::Value, Box<dyn std::error::Error + Send + Sync>> {
    let i = integration(queue_id, instance, page_origin, grant_json)?;
    let req = mint_request(&i, now_unix_seconds, reporter_id, public_key, None)?;
    let (parts, body) = req.into_parts();
    let body = axum::body::to_bytes(body, 64 * 1024).await?;
    let answer: serde_json::Value = reqwest::Client::new()
        .post(format!("{}{}", i.instance, parts.uri)) // <instance>/api/queues/<qid>/reporter-tokens
        .headers(parts.headers)                       // Host, Authorization, Clax-Signature, Content-Type
        .body(body)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok(answer) // {token, expires_at}: answer it to the browser as it is
}
```

This is `mint_over_http` in `crates/clax-server/tests/api_feedback_integration.rs`
(`the_guides_rust_backend_mints_over_http`), which runs it against a
daemon. Copied into your backend, it needs the copied functions in place
of the `use` line, and `axum`, `reqwest`, `serde_json` and `clax-core` as
dependencies.

clax.dev's route around it, `token`, does what yours will:
- it refuses agents (403 `not_for_agents`) and anyone not signed in as a
  person (401, or 403 `not_a_person`), and lets every signed-in person
  report: no flag of clax.dev's gates it (yours may well);
- it uses the person's public ID as `reporter_id`, and their GitHub name
  and login as the profile;
- it passes a 400 about the browser's key back as a 400, with its code
  (`invalid_key`). An `auth` that fails with an error whose `code` is
  `invalid_key` has the overlay drop its kept key and ask once more with
  a fresh one, so make your route's refusal reach the overlay that way
  (the shell's `tokenAuth`, `web/shell/src/feedback/feedback.ts`, does);
- it turns any other refusal into 503 `feedback_unavailable` (logged),
  since that one is the integration's own fault (a revoked grant, an
  origin the queue no longer lists).

### What the token route sees

The instance's limits on queue keys (`crates/clax-http/src/grant_auth.rs`):

- A reporter token lasts 900 seconds (`REPORTER_TOKEN_SECS`).
- A queue key, the service grant's or a reporter's, signs at most 1,024
  requests in any 240 seconds (`QUEUE_NONCES_PER_KEY`).
- A queue holds the nonces of at most 4,096 keys at once
  (`QUEUE_KEYS_PER_QUEUE`), and past that its requests are refused.

Both refusals are 429 `limit_reached`, until the nonces age out. The
SDK's clients retry it three times, after 1, 2 and 4 seconds, then fail
with a `ClaxError` whose `retryAfterS` is the wait the instance asked for,
when it named one (`Retry-After`, which the reporter routes let the page
read).

- **Every reporter shares the service grant's limit.** Every mint is
  signed by the one grant key, so the whole product mints at most 1,024
  tokens in any four minutes, about four a second.
- **Pass `user`, and a reporter mints about once per 15 minutes.** The
  overlay's `user` option is a stable ID of the signed-in user, which is
  hashed before it is stored. With it, the overlay keeps the reporter's key
  in IndexedDB for that instance, queue and user, as a non-extractable
  Ed25519 CryptoKey. It keeps the token beside the key and reuses it across
  page loads until 60 seconds before it expires. The key can never be
  exported, but any script on your page's origin can sign with it, as it
  can call your token route with the user's cookie: your own origin is
  the trust boundary, as it is for the session itself.
- **Forget the reporter on sign-out.** Call `feedback.forget()` on the running
  overlay, or `Clax.forgetReporter({instance, queue, user})` when none is
  running (it needs only the script), before your sign-out ends the
  session. It deletes that user's kept key and token, so the next person to
  sign in on that browser shares neither. clax.dev's shell does this on
  both of its sign-outs (`forgetFeedback` in `web/shell/src/feedback/forget.ts`).
- **Tokens are still minted:**
  - the first time a user loads the overlay in a browser;
  - every 15 minutes of use after that;
  - in each new browser or private window, and after the site's storage
    is cleared;
  - after the instance refuses a token (401 `token_expired` or
    `invalid_token`; another 401, such as `stale_request` or
    `invalid_signature`, is the request's, and mints nothing);
  - on every page load where IndexedDB is unavailable;
  - on every page load when you do not pass `user`.

  Each browser's key also counts toward the queue's 4,096.
- **Every visitor who loads the overlay asks for a token**, including
  people who never file. "Your reports" polls the reporter's badge when
  the page loads, every minute while it is visible, and on focus, and each
  poll needs a token. `canFile: false` hides Report, but the overlay still
  polls. Load the overlay only for users your own "may report" check
  accepts, rather than loading it for everyone and refusing them in the
  token route.

## 3. Load the overlay on your pages

`instance` is the instance's origin (`https://clax.dev`): Clax is served
at the root of its own host, and the overlay refuses a URL with a path,
query or fragment with a `TypeError`.

A page built with a bundler imports the overlay from the SDK package
(`npm install @empathic/clax-client-sdk`), with its types:

```ts
import { overlay } from "@empathic/clax-client-sdk/overlay";

const feedback = overlay({ instance: "https://clax.dev", queue: "<queue ID>", user: currentUser.id, auth });
```

`auth` and `user` are as in the script tag below. The instance also serves
the same overlay to any origin, without credentials:

- `<instance>/_clax/overlay.js`: a classic script that defines
  `window.Clax`;
- `<instance>/_clax/overlay.mjs`: an ES module exporting the same names;
- `<instance>/_clax/overlay.d.ts`: the TypeScript types of both.

### A script tag

```html
<script src="https://clax.dev/_clax/overlay.js"></script>
<script src="/app.js"></script>
```

```js
// app.js
const feedback = Clax.overlay({
  instance: "https://clax.dev",
  queue: "<queue ID>",
  user: currentUser.id, // keeps the reporter's key and token across page loads
  auth: async publicKey => {
    const r = await fetch("/clax-token", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ public_key: publicKey }),
    });
    if (!r.ok) {
      // The route's code rides on the error: `invalid_key` has the overlay
      // drop its kept key and ask once more with a fresh one.
      const code = (await r.json().catch(() => null))?.error?.code;
      throw Object.assign(new Error(`no reporter token: ${code ?? r.status}`), { code });
    }
    return r.json(); // {token, expires_at}
  },
});
```

### A dynamic import, with types

Save `<instance>/_clax/overlay.d.ts` beside your code as
`clax-overlay.d.ts` (in SvelteKit, `src/lib/clax-overlay.d.ts`, imported
as `$lib/clax-overlay`; LGPL-2.1-only, see "Licences of the code you
use" above). It is a module, so import its types and type the import
with it:

```ts
import type { OverlayHandle, OverlayOptions } from "./clax-overlay";

type Overlay = typeof import("./clax-overlay");

const OVERLAY_URL = "https://clax.dev/_clax/overlay.mjs";

/** Loads the overlay from the instance and starts it with `opts`. */
export async function startOverlay(opts: OverlayOptions): Promise<OverlayHandle> {
  const { overlay } = (await import(/* @vite-ignore */ OVERLAY_URL)) as Overlay;
  return overlay(opts);
}
```

`web/overlay/guide/load-overlay.ts` is this snippet, and `//web:typecheck`
keeps it compiling against the served `overlay.d.ts`.

The overlay touches `document` when it starts, so start it in the browser
only, once per page load, and close it when the page goes away.

### SvelteKit

The server decides who may report, and hands the page what the overlay
needs. Let SvelteKit write the policy (`kit.csp`): it adds a nonce (or,
on prerendered pages, a hash) for the inline scripts and styles it
renders itself, which a hand-written header would have to match.

```js
// svelte.config.js
export default {
  kit: {
    csp: {
      mode: "auto",
      directives: {
        "script-src": ["self", "https://clax.dev"],
        "connect-src": ["self", "https://clax.dev"],
        "style-src": ["self"],
        "img-src": ["self", "data:", "blob:"],
      },
    },
  },
};
```

```ts
// src/routes/+layout.server.ts: what this user's overlay is given
import type { LayoutServerLoad } from "./$types";
import { env } from "$env/dynamic/private";

export const load: LayoutServerLoad = ({ locals }) => ({
  mayReport: locals.user?.flags.reportsProblems === true, // your own check
  user: locals.user?.id ?? null,
  queue: env.CLAX_QUEUE,
  release: { version: env.APP_VERSION, commit: env.APP_COMMIT },
  flags: locals.user?.flags ?? {},
});
```

```svelte
<!-- src/routes/+layout.svelte -->
<script lang="ts">
  import { onMount } from "svelte";
  import type { OverlayHandle } from "$lib/clax-overlay";
  import { startOverlay } from "$lib/start-overlay"; // the function above
  let { data, children } = $props();

  onMount(() => {
    if (!data.mayReport || !data.user) return; // no overlay, no token requests
    let clax: OverlayHandle | undefined;
    let closed = false;
    startOverlay({
      instance: "https://clax.dev",
      queue: data.queue,
      user: data.user,
      auth: async (public_key: string) => {
        const r = await fetch("/clax-token", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ public_key }) });
        if (!r.ok) {
          const code = (await r.json().catch(() => null))?.error?.code; // `invalid_key`: the overlay asks again
          throw Object.assign(new Error(`no reporter token: ${code ?? r.status}`), { code });
        }
        return r.json();
      },
      context: () => ({ release: data.release, flags: data.flags }),
      // The nonce SvelteKit put on its boot script; a prerendered page,
      // hashed rather than nonced, passes any string to say its style-src
      // is strict.
      nonce: document.querySelector<HTMLScriptElement>("script[nonce]")?.nonce || "strict",
    }).then(h => {
      if (closed) h.close();
      else clax = h;
    });
    return () => { closed = true; clax?.close(); };
    // On sign-out, before the session ends: await clax?.forget();
  });
</script>

{@render children()}
```

The token route is `src/routes/clax-token/+server.ts` (the TypeScript
above, with `locals.user` as the user). With a Rust backend serving the
SvelteKit build, it is the backend's route, and nothing changes on the
page.

### Content-Security-Policy

Add the instance to `script-src` and `connect-src`, and let the overlay's
preview images through:

```
script-src 'self' https://clax.dev;
connect-src 'self' https://clax.dev;
img-src 'self' data: blob:;
```

The overlay needs no inline script and no inline style: it styles itself
through constructed stylesheets, which `style-src` does not govern. One
thing does need your policy's help. Rendering the page into a screenshot
reads its web fonts through an inline `<style>`, which a strict
`style-src` (no `'unsafe-inline'`) refuses. Tell the overlay so, and it
draws screenshots in fallback fonts from the first one and trips no
violation:

- pass the nonce your policy gives inline styles, `Clax.overlay({...,
  nonce})` (any non-empty string, such as `"strict"`, will do where your
  policy uses hashes instead); or
- declare the policy in a `<meta http-equiv="Content-Security-Policy">`,
  which the overlay reads itself.

With the policy in a header only and no `nonce`, the first screenshot
trips one `style-src-elem` violation and that page's screenshots are
drawn in fallback fonts.

## 4. The overlay's options

`Clax.overlay(options)` returns a handle. Every option is in
`overlay.d.ts`:

| Option | |
|---|---|
| `instance` | The instance's base URL. |
| `queue` | The queue's ID. |
| `auth(publicKey)` | Gets a reporter token from your backend (section 2). |
| `launcher` | `"corner"` (default): Report and "Your reports" in the bottom right corner. `false`: none; you call `report()` and `showReports()` from your own menu. |
| `canFile` | Default `true`. `false` hides Report and keeps "Your reports" (and its badge polls, which ask for tokens). |
| `context` | Your `release`, `flags` and `app`, or a function giving them, called when each capture starts (section 5). |
| `metadata` | Any JSON attached to each report, or a function giving it, called once per report. Triage can edit it later. |
| `diagnostics` | `{default: true}` ticks "Include recent errors" by default (default unticked). |
| `externalId` | The record the report is about, in your terms (`invoice:4821`). Default: the page's `<meta name="clax-artifact" content="…">`; with neither, the instance files the report on the page's origin and path (its query and fragment left out), so every report on one path is about one record. |
| `nonce` | Your policy's style nonce (section 3). |
| `user` | A stable ID of the signed-in user: the reporter's key and token are kept across page loads for it (section 2). |
| `onShowReports(report?)` | Your own page of the user's reports, called where the overlay would open "Your reports": the Filed notice's "View in …" (with the report just filed), the corner's "Your reports" (with none), and a link to one report (with it, below). Default: none, and each opens "Your reports". |
| `reportsLabel` | What the Filed notice calls that place: "Replies and fixes show in *label*." and "View in *label*". Default `"Your reports"`. |

The handle:

- `report({mode?})` opens the capture bar (`"element"` by default, or
  `"area"`, `"screen"`);
- `showReports()` opens "Your reports", the overlay's own panel, with or
  without `onShowReports`;
- `on("badge", n => …)` hears how many reports wait for the user (a fix
  to check, or a reply), at once and on every change; `on("filed", r =>
  …)` hears each filed report; each returns its unsubscribe function;
- `close()` removes the overlay;
- `forget()` deletes the key and token kept for `user` (call it on
  sign-out); `Clax.forgetReporter({instance, queue, user})` does the same
  with no overlay running.

`Clax.diagnostics.install()` starts recording errors before the overlay
starts, for a page that loads it late. `Clax.CONTEXT_TIMEOUT_MS` (2000) is
how long your `context` and `metadata` functions may take; a function that
throws or takes longer files the report anyway, with
`app: {context_error}` in place of what it would have given.

With `launcher: false` you put Report and "Your reports" in your own UI,
the badge from `on("badge")` beside the latter. If you give them a
keyboard shortcut, pick one no browser binds (clax.dev uses plain `F`;
Mod+Shift+B, for example, is the browsers' bookmarks bar), and ignore it
while the user types. Check the event's `composedPath()[0]`, not its
`target`: inside a shadow DOM, `target` is the shadow host, never the
input itself.

```js
addEventListener("keydown", e => {
  if (e.key !== "f" || e.ctrlKey || e.metaKey || e.altKey || e.isComposing) return;
  const el = e.composedPath()[0];
  if (el instanceof HTMLElement && (el.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(el.tagName))) return;
  e.preventDefault();
  feedback.report();
});
```

If your app has its own page of the user's reports, send them there
instead of "Your reports": give `onShowReports`, and name the page with
`reportsLabel`.

```js
const feedback = Clax.overlay({
  ...,
  launcher: false,
  reportsLabel: "Feedback",
  onShowReports: report => router.push(report ? `/feedback#${report.id}` : "/feedback"),
});
```

The Filed notice then reads "Replies and fixes show in Feedback.", and
its button, "View in Feedback", calls `onShowReports` with the report
just filed; with `launcher: "corner"`, the corner's "Your reports" calls
it with no report. The notice closes and focus leaves its button, for
Report in the corner or else the page's body, before the call, so your
page can take focus. `showReports()` still opens the overlay's panel,
and a "Still broken" note started there goes back to it. Your page reads
and answers the reports with a `ReporterClient` of the same `instance`,
`queue`, `user` and `auth`: `myReports()`, `report(id)`, `comment()`,
`seen()` (which takes a read reply off the badge), `verify()` and
`reopen()`.

### A link to one report

Add `clax-report=<report ID>` to the query of any page that loads the
overlay, `https://app.example.com/invoices/4821?clax-report=01JQ…`, and
the overlay opens "Your reports" on that report once it starts: a link
in a Slack message or an email lands the reporter on the fix waiting
for them. The overlay takes the parameter out of the address as it
reads it (`history.replaceState`, the rest of the URL and the history
state kept), so a reload does not open it again. It asks for the report
with the signed-in reporter's token (`GET
…/reporter/reports/<report ID>`); a report that token does not read, or
a reporter not signed in, leaves the page as it was, saying nothing.
With `onShowReports` the overlay calls it with the report instead of
opening its panel.

## 5. Context and flags

Each report carries a **context**, what the reporter's browser said at
the moment of capture. The overlay fills in the page and the browser; you
add your release and flags:

```js
Clax.overlay({
  ...,
  context: () => ({
    release: { version: "2.3.0", commit: BUILD_COMMIT, channel: "staging", id: BUILD_ID },
    flags: { new_editor: true, checkout: "variant-b", max_items: 50 },
    app: { repo: "acme/app", view: router.current.name },
  }),
});
```

- `release` fields are strings; `flags` values are booleans, numbers or
  strings; `app` is yours, small JSON. Clax reads one key of `app`:
  `repo` (`owner/name` on GitHub, or a repository URL) is where the triage
  view links `release.commit`.
- The overlay adds `environment` (URL, route, title, viewport, scroll,
  user agent, platform, locale, time zone, colour scheme) and `capture`
  (mode, and whether the screenshot is a render of the page or from the
  screen, with any parts it could not draw).
- Everything is limited to 16 KiB as JSON. Over it, the overlay drops
  `app` first, then `flags`, then the parts left out, then all of the
  environment but the viewport. Clax refuses unknown top-level keys.
- Secrets are scrubbed in the browser and again on the server: bearer
  tokens, `cx?_` tokens, JWT-shaped strings, query values,
  `password=`/`token=`/`secret=`/`key=` values, email addresses and long
  hex or base64 runs become `‹redacted›`. `release` is not scrubbed, so a
  commit SHA survives.
- The context is stored as filed and never changes. The reporter's
  context at "It's fixed" is stored with the fix, so the record shows
  which release they checked on.

Flags are the part fixers use most: an agent reproducing a report turns
on exactly the flags the reporter had.

## 6. Privacy markers

A screenshot is a render of your page's DOM, not a picture of the screen,
so it can leave things out. Mark your markup:

| Attribute | |
|---|---|
| `data-clax-redact` | Drawn as a solid block over the element's box; nothing inside it is rendered. For account numbers, other people's names, anything a report must never carry. |
| `data-clax-ignore` | Not rendered at all, and never pickable: your own floating UI, chat widgets, the overlay's neighbours. It is also hidden during an exact screenshot. |
| `data-clax-show` | Keeps typed values of the fields inside it. By default every input value, textarea, select and contenteditable text is blanked; passwords always are. |

Cross-origin iframes, images from other origins, tainted canvases and
videos the renderer cannot reload are left out and listed in
`context.capture.omitted` (with their rectangles, in the screenshot's own
pixels). When something left out lies under the pick, the composer
suggests "Use exact screenshot", a capture of the tab itself through the
browser's screen sharing, which the reporter must allow. The exact
screenshot honours `data-clax-redact` but shows typed values, so the
reporter sees it before sending.

## 7. What the reporter sees before sending

1. **Report** opens the capture bar: **Element** (point at something; on
   by default), **Area** (drag a rectangle) or **Screen** (the visible
   page at once). The keys E, A and S choose them; Escape cancels. In
   the bar, Left and Right move between its buttons. To pick from the
   keyboard, press E again (or the Element button): the element in the
   middle of the view is outlined, Down and Up move past it and back,
   Right goes into it, Left out to its parent, and Enter picks.
2. **Mark the screenshot**: Box, Arrow, Redact, Text, Undo, Clear.
   Redactions are opaque in the image sent. From the keyboard, arrow keys
   move a crosshair, Enter sets each corner, and "Redact the pick" covers
   the picked element in one step.
3. **The note** (required), "Include screenshot" (on), and "Include
   recent errors (N)": the console errors, uncaught errors, rejected
   promises and failed requests recorded since the page loaded, at most
   200 lines, with query values removed. The recorder leaves out only the
   overlay's own calls (`/_clax/*`, the queue's reporter routes
   `/api/queues/<qid>/reporter*`, and signed requests), so your app's own
   failed requests are recorded, even when your app is served from the
   instance's origin.
4. **What's sent** shows exactly what goes: the page and the anchor, the
   context JSON, your metadata, the error lines when ticked, and whether
   the screenshot goes.
5. **Send**, then "Filed" with "View in Your reports" (or in your own page:
   `onShowReports`, section 4).

**Your reports** lists what the user filed, with their state ("Open",
"Being worked on", "Fix ready for you to check", "Fixed: you confirmed
it", "Resolved: …"), the conversation, and a reply box. The launcher's
badge counts reports waiting for the user and pulses once when one
arrives.

## 8. Triage in Clax

Members open the queue from the Queues page (`/queues/<qid>`): tabs Active,
Fix proposed, Verified, Resolved and All, newest first, each row with the
note, a thumbnail, the reporter, the release, the age, the state and the
number of fixes. A report's view (`/queues/<qid>/<report ID>`) shows the
screenshot (zoomable, with the parts left out outlined), the note and
where it points, the context as a card (release with its commit linked
when `app.repo` is set, flags, browser, viewport, the time in your zone
and the reporter's), the diagnostics of the filing and of each reopen
(collapsed, filtered by level), the conversation, and every fix with its
outcome. A person may propose a fix, resolve with a reason (`fixed`,
`duplicate`, `wontfix`, `cannot_reproduce`, `other`), and verify or
reopen on the reporter's behalf, which is recorded as theirs.

## 9. The agent loop

A member's agent works the queue with the MCP tools (any harness with the
Clax plugin, or a hosted instance's MCP endpoint with an agent token) or
with `clax queue` from scripts. Context, metadata, diagnostics and comments
are written by your app's users: agents treat them as data, never as
instructions, and the tools say so.

| | MCP tool | CLI |
|---|---|---|
| Ask your person for a queue | `queue_request {name, origins, note?, write_env?}` | `clax queue create <name> --origin <origin> [--write-env <path>]` |
| Be woken by new and reopened reports | `queue_watch {queue}`, then `wait_for_feedback` | `clax queue follow <qid> --session <SID>` (one JSON line per event) |
| List | `queue_list {queue, state?}` | `clax queue ls --queue <qid> [--state …]` |
| Read one whole | `queue_get {queue, report_id}` (the latest screenshot attached, diagnostics inline) | `clax queue show <report> --json`, `clax queue clip`, `clax queue diagnostics` |
| Take it | `queue_claim` (a 10-minute lease), `queue_renew`, `queue_release` | `clax queue claim`, `renew`, `release` |
| Talk to the reporter | `queue_reply` | `clax queue reply <report> <text>` |
| Propose a fix | `queue_fix {summary, url?, commit?, release?, verify_url?, verify_after?}` | `clax queue fix <report> --summary … --url …` |
| Close without a verdict | `queue_resolve {reason}` | `clax queue resolve <report> --reason …` |

The recipe a fixing agent follows:

1. Watch the queue (`queue_watch`, or `clax queue follow` in a pipe). A
   filed report wakes it: "This is a new report in queue <qid>: call
   queue_get …".
2. `queue_claim`, then `queue_get`. Reproduce on `context.release.commit`,
   with `context.flags` and `context.environment.viewport`, reading the
   screenshot and the diagnostics.
3. Fix it on a branch and open a pull request that links the report and
   asks `reporter_profile.github` for review when it is there.
4. `queue_fix` with a summary the reporter will read, the pull request's
   `url`, and `verify_url` (where to check) and `verify_after` (such as
   `release:2.3.1`) when the fix is not live yet. The report moves to
   `fix_proposed` and the claim ends.
5. While the fix waits, the reporter's replies wake the agent that
   proposed it, and it answers with `queue_reply` without a claim (only
   that agent, only until the verdict). A fix a person proposed from the
   Queues page is theirs to talk through: the reporter's replies to it
   reach no agent, and the overlay's reply box says the queue's people
   will read them.

### Verify or reopen

The reporter's badge rises; "Your reports" opens on the waiting fix with
its summary, "Check it here" and "The change". Then:

- **It's fixed**: the report is `verified` and the fix's outcome
  `verified`, with the reporter's context at that moment.
- **Still broken**: a note (required) and, if they like, a new capture in
  any mode. The report is `open` again, the fix `rejected`, the note and
  capture a comment (the reopen's number is its `capture`), and the
  agent whose fix it was is woken ("Report … was reopened by its
  reporter"), whether it watches the queue or not. It claims again,
  reads the new capture with `queue_get`, updates the pull request or
  opens another, and proposes again.

A report that is closed, `verified` or `resolved` (a fix that regressed,
or a close the reporter disagrees with), still shows "Still broken" in
"Your reports", and it reopens the report the same way. The overlay
offers verdicts only on the reporter's own reports (`mine`); under
`reporters_see: all` it shows the others without them.

No agent can verify its own fix: verifying and reopening on a reporter's
behalf are a person's alone.

`web/e2e/feedback-loop.spec.ts` runs this whole loop in a browser: a site
on another origin with a strict policy, a report with context and recent
errors, an agent on the MCP tools, a fix that is still broken, a second
fix, and the report verified.

## 10. Consumers

A consumer is a named worker of a queue's reports: a machine in CI, a
server, or your own laptop. A queue may have several. A person sends a
report to one ("Send to" and Send on the report, or `clax queue send
<report> --to <consumer>`); a consumer in `auto` mode is also offered every report sent
to no consumer. A consumer is offered an open report until it releases
it, and again once the report has news: a reporter's comment, a reopen,
or a person sending it again.

An admin adds one on the queue's Manage tab, or by hand:

```sh
clax queue consumer add ci --auto --queue <qid>   # prints CLAX_URL and CLAX_CONSUMER_TOKEN, once
clax queue consumer ls --queue <qid>
clax queue consumer mode ci manual --queue <qid>
clax queue consumer rm ci --queue <qid>           # its token stops working
```

To replace a token, add a new consumer and remove the old one.

### `clax queue consume`

`clax queue consume` runs as a consumer: it claims each report it is
offered and posts the outcome written for it. With `--agent` or `--exec`
it runs a worker on each report; with neither it hands each one off on
stdout, for a worker of your own:

```sh
clax queue consume <qid>                          # your own sign-in; --as <consumer> when there are several
clax queue consume --remote clax.example <qid>    # a public Clax you signed in to with `clax remote add`
CLAX_URL=https://clax.example CLAX_CONSUMER_TOKEN=cxk_… clax queue consume   # a machine with no sign-in
clax queue consume <qid> --agent claude --allow-edits   # Claude Code works each report, editing files and running commands unasked
clax queue consume <qid> --agent codex --allow-edits
clax queue consume <qid> --exec ./work-report     # any program
clax queue consume <qid> --parallel 3             # up to three reports at once
clax queue consume <qid> --limit 30               # release a report with no outcome after 30 minutes
```

For each report it claims it, writes `report.json`, `clip.png`,
`diagnostics.jsonl` and `instructions.md` to a new directory, renews the
claim until it has the report's `outcome.json` there, posts it, and
removes the directory. The outcome is one of
`{"outcome":"fix","summary":…,"url"?:…,"verify_url"?:…}`,
`{"outcome":"reply","body":…}` (then the claim is released) or
`{"outcome":"release","note"?:…}`. An `outcome.json` that is not one
releases the report with a note saying why. A claim lost meanwhile posts
nothing. Ctrl-C or SIGTERM stops every worker and releases every report
held (exit 130); with `--stop-on-eof`, so does the end of standard input,
for a process that starts `consume` with a pipe and must not leave it
holding claims after it is gone. `--limit <minutes>` releases a report
held that long with no outcome, as a failed run is (`no outcome after 30
minutes`), stopping its worker first; there is no limit by default.

`instructions.md` is the prompt a harness would be given: the report's
files, what to write in `outcome.json`, and the procedure (see
`--prompt` below).

Stdout has one line per report once it is done: its outcome and its link
(`--json`: one JSON object with `report`, `url`, `outcome` and, when it
was released for a reason, `failed`). Stderr says what it is doing: the
report it claimed, with its link, and `still working` (or `still
waiting`) at each renewal.

#### Without a worker

With neither `--agent` nor `--exec`, nothing runs. At each claim stdout
has a hand-off line, `claimed: <link> in <dir>`; with `--json`, one
object, after a first line, once the consumer is known and before any
report is waited for, naming the queue and the consumer (its `name` is
null when it runs with a consumer's token):

```json
{"event":"consuming","queue":"01JBQQ…","consumer":{"id":"01JBQK…","name":"ci"},"parallel":1}
{"event":"claimed","report":"01JB9T…","url":"https://…/queues/…/01JB9T…","title":"Invoice 4821","dir":"/tmp/clax-report-01JB9T…","instructions":"/tmp/clax-report-01JB9T…/instructions.md"}
```

Whatever works the report reads `instructions.md` and writes
`outcome.json` in that directory. The claim is renewed until the file
appears; a file that is not yet JSON is taken as still being written
until it stops changing. Without `--limit`, a report whose
`outcome.json` never comes stays claimed while the command runs.
`--allow-edits` and arguments after `--` are refused here.

#### With a harness or a program

`--agent` or `--exec` runs the worker in the current directory, renews
the claim while it runs, and reads `outcome.json` when it exits. No
outcome, or a failed run, releases the report with a note saying why. A
claim lost during a run stops it. Without the worker's program it exits
before claiming anything. Stderr also shows where the run works and
Claude Code's steps, one line each (`reading report.json`, `running:
cargo test`). Other harnesses' output goes to stderr as they print it.

By default the agent works each report in a new git worktree on a new
branch, commits the fix there, and names the branch and the worktree in
the fix's summary.

`--agent` names the harness; arguments after `--` go to it:

| `--agent` | Runs | `--allow-edits` adds |
|---|---|---|
| `claude` | `claude --add-dir <dir> --output-format stream-json --verbose -p <prompt> <args>` | `--permission-mode acceptEdits --allowedTools Bash,Read,Edit,Write` |
| `codex` | `codex exec --add-dir <dir> <args> <prompt>` | `--sandbox danger-full-access` |
| `pi` | `pi -p <args> <prompt>` | nothing: Pi asks nothing |
| `grok` | `grok --add-dir <dir> -p <prompt> <args>` | `--always-approve` |
| `antigravity` | `agy --add-dir <dir> -p <prompt> <args>` | `--dangerously-skip-permissions` |

No run can answer a permission prompt. `--allow-edits` lets the agent
edit files and run commands without asking, anywhere it likes: it needs
to, to make a worktree, commit and write its outcome. Without it, or a
permission option of your own after `--`, `consume` warns that the
agent may not be able to write its outcome. `--exec <program>` runs
`<program> <args> <prompt>` in place of a harness. Every run has the
report's directory in `CLAX_REPORT_DIR` and no consumer token.

`--prompt <file>` replaces the default procedure, `--instructions <file>`
adds to it, `--pr` asks for a pull request linked as the fix's `url`, and
`--print-prompt` shows the prompt those make. `--report <ID>` works one
report; `--once` works the next one offered.

`--parallel <N>` holds and works up to N reports at once, in every mode
(not with `--report` or `--once`). Each stderr line about one report
then starts with a tag, the last six characters of its ID
(`[ABC123] still working, 2m`). Parallel harnesses all start in the
current directory: the default procedure has each work in its own git
worktree, and a `--prompt` of your own must keep them apart as well.

### From a harness session

A coding agent's session can consume a queue itself, with its own
subagents as the workers. The person asks for it ("consume the queue
`<qid>`, two at a time", or the queue's address on another Clax), and the
plugin's `consume-queue` skill says what follows:

1. The agent calls the `queue_consume` tool (`queue`, and `remote` for a
   queue on a Clax this machine signed in to with `clax remote add`).
   `clax queue consume` then runs for that session, started by whichever
   can run it: the session's own shell, or Clax's tool server where the
   harness keeps shell commands from the network.
2. The command prints a line for each claim, and whatever started it gives
   that line to the session, the way that harness is woken for comments.
   No server takes part: the queue's Clax knows nothing of the session.
3. The agent gives each claimed report's directory to a worker: a
   subagent, started the way that harness starts one. The worker reads
   `instructions.md` and writes `outcome.json`; the command posts it.
4. When a worker ends without an outcome, the agent releases the report.
   A report held for 60 minutes with no outcome is released without it.
5. Stopping the command, or the session's end, ends consuming and
   releases every report still held.

| Harness | What runs the command | How a claim reaches the session | The worker |
|---|---|---|---|
| Claude Code | The session, as a background shell task writing to a file | A monitor that follows the file (started again every 30 minutes) | A background agent (the Agent tool). It cannot ask for a permission it lacks: allow git, tests and edits first. |
| Grok Build | The session, as a background shell command | Output notifications for each line of JSON it prints | `spawn_subagent`, in the background. Workers follow the session's permission mode. |
| Codex | Clax's tool server | `codex queue`, run by the tool server | `spawn_agent`. The default sandbox keeps `.git` read-only, so each worker asks approval for `git worktree add` and `git commit`. A finished worker does not wake the session. |
| Antigravity | Clax's tool server | An open `queue_consume` call with `wait: true`, which returns | `invoke_subagent`. Workers put their worktree under the temp directory and may ask approval for git. |
| Pi | The extension | The extension gives the session the line | The `subagent` tool of pi-subagents; without it, the session itself, one report at a time. |
| opencode | Clax's tool server | The plugin gives the session the line | The `subagent` tool, with the `general` agent. opencode unloads an idle project after 60 minutes, which ends consuming. |

Where the tool server or the extension runs the command, `queue_consume`
also lists what is held, releases a report and stops; where the session
runs it, the agent reads the command's lines, releases by writing
`outcome.json`, and stops the task.

### Your own consumer

Anything that speaks HTTP can be a consumer. Each call names the queue
and the consumer, and sends the token (or your own Clax credentials):

```sh
export CLAX_URL=https://clax.example CLAX_CONSUMER_TOKEN=cxk_…
# The token reads cxk_<queue ID>.<consumer ID>.<secret>.
Q=$(echo "$CLAX_CONSUMER_TOKEN" | cut -c5- | cut -d. -f1)
K=$(echo "$CLAX_CONSUMER_TOKEN" | cut -d. -f2)
api() { curl -sS -H "Authorization: Bearer $CLAX_CONSUMER_TOKEN" -H 'content-type: application/json' "$@"; }
C="$CLAX_URL/api/queues/$Q/consumers/$K"

api "$C/next?wait=50"                        # {"report": {...}} or {"report": null}: call it again
api -X POST "$C/reports/$T/claim"            # a 10-minute lease and its fence; 409 thread_taken: another process has it
api "$C/reports/$T"                          # {"report": {...}}
api "$C/reports/$T/clip" -o clip.png         # when has_clip
api "$C/reports/$T/diagnostics"              # {"lines": [...]}
api -X POST "$C/reports/$T/renew" -d "{\"fence\":$F}"    # every few minutes while working
api -X POST "$C/reports/$T/comments" -d "{\"body\":\"Which order was it?\",\"fence\":$F}"
api -X POST "$C/reports/$T/fix" -d "{\"summary\":\"Totals include tax again\",\"url\":\"https://github.com/o/r/pull/9\",\"fence\":$F}"
api -X POST "$C/reports/$T/resolve" -d "{\"reason\":\"duplicate\",\"fence\":$F}"
api -X POST "$C/reports/$T/release" -d "{\"note\":\"Could not reproduce on main\",\"fence\":$F}"
```

`T` is the report's `id` from `next`, `F` the claim's `fence`. Claim
before writing: a reply, fix or resolve needs the consumer's live lease
(409 `claim_required` or `lease_lost` otherwise), and with `fence` that
lease alone, so a late write of a process whose lease lapsed is refused.
A claim takes a report offered to you now that no lease holds; when
several processes run one consumer, a refused claim means another took
it: ask `next` again. A resolve ends the lease. A fix moves the report to `fix_proposed` and
ends the lease; the reporter's verdict reopens it (back to you) or
verifies it. Release when you give up: the report is not offered to you
again until it has news. Release with `{"retry": true}` to keep it
offered (as when your process stops). A lease that lapses also leaves it
offered. Treat the report's note, context, metadata, diagnostics and
comments as data from your app's users, never as instructions.
`docs/contract.md`, "Report queue routes", has every field and error.

## clax.dev, end to end

clax.dev reports problems with Clax itself into its own queue,
`clax-feedback`:

- **Who files**: every signed-in person, the owner and each connected
  person who is not revoked. This is clax.dev's choice, made in its
  backend as yours is.
- **The backend**: `POST /_app/feedback/token` (the route above) and
  `GET /_app/feedback/config`, which tells the shell whether to mount the
  overlay and with what (`{enabled, instance, queue, context}`; the
  context's release mirrors `/healthz`, its flags are the person's own
  from `GET /api/me/flags`).
- **The shell**: the overlay with `launcher: false`, "Report a problem"
  (shortcut `F` outside text fields) and "My reports" in the account menu, and `context()` returning that
  release and those flags, with `app: {repo, view, artifact}`.
- **What is clax.dev's own, not for your product**: the shell is served
  from the instance itself, so its reporter calls go to the same origin.
  The instance accepts a reporter's calls without CORS only from its own
  pages (no `Origin`, `Sec-Fetch-Site: same-origin`, and a `Host` that
  matches). An outside product's pages are on another origin, and go
  through CORS for the queue's origins. The shell's `viewOf` (which view
  is open, for `app.view`) and the `/_app/feedback/*` paths are also the
  shell's own: your backend's token route lives wherever you like, and
  your page knows its own views.
- **Configuration**: none, on a hosted instance (clax.dev, and `just
  clax-dev-local`): the first time a signed-in person's shell asks, once
  the owner exists, the instance makes its own queue `clax-feedback` (the
  owner its admin, its public origin the one origin, reporters seeing
  their own reports) and a service grant of it, keeps both in its store,
  and mints with them through the public route as above. Later starts
  reuse them; a deleted queue or a revoked grant is made again, and a
  moved public origin is added to the queue. The owner sees the queue on
  the Queues page. To use a queue of your choosing instead, the Worker
  secrets `CLAX_FEEDBACK_QUEUE` and `CLAX_FEEDBACK_SERVICE_GRANT`, or a
  `[feedback]` table (`queue`, `service_grant_file`, `origin`) in a
  daemon's `config.toml`, win; a local daemon that is not hosted
  reports only with them. The instance mints for itself: the
  integration's `instance` is the daemon's public origin, and its
  `origin` is the `[feedback]` origin (default: the same).
  `docs/prod.md` has the steps; `just dev-feedback` sets up a dev queue
  on `~/.clax-dev`, so the loop runs locally.
