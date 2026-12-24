import type { Working } from "./view/working-model";
import { readJson as json } from "./trouble";

export { ApiError } from "./trouble";

export type Artifact = {
  id: string; title: string; description: string | null; icon: string | null;
  /** It has no title of its own: `title` is its page's `<title>`, else "Untitled" (docs/contract.md "Title on create"). */
  untitled?: boolean;
  created_at?: string; updated_at: string; current_version: number; pinned: boolean;
  capabilities?: Record<string, unknown>; contract_version?: string; owner_session_id?: string | null;
  /** From `GET /api/artifacts` and `GET /api/artifacts/<id>`: the owner session exists and has not ended. */
  owner_live?: boolean;
  /** From `GET /api/artifacts` and `GET /api/artifacts/<id>`: the owner session's harness, when it exists. */
  owner_harness?: string | null;
  /** From the same routes: the owner session's agent name (spec 2026-10-08 §11), when it has one. */
  owner_name?: string | null;
  /** From `GET /api/artifacts` and `GET /api/artifacts/<id>`: the artifact's people and agents. */
  participants?: Participants;
  /** Who is working on it now (never a session ID). */
  working?: Working[];
  /** `html` (published by an agent) or `live` (a live page, made from Chrome with the Clax extension). */
  kind?: "html" | "live";
  /** A live page's key: its origin (its site's key), its path, the page on
   * its site's most recently used origin, and its site's origins, the most
   * recently used first (spec 2026-10-05 §7.2). */
  live?: { origin: string; path: string; page_url: string; origins?: string[]; merged_into?: string; merged_into_url?: string | null } | null;
  /** From `GET /api/artifacts/<id>` and the bootstrap: the artifact and
   * version a fork was made from, with the source's title, or null when
   * the viewer may not read it (or it was deleted). Absent on an artifact
   * that is no fork. */
  forked_from?: ForkedFrom;
  /** From `GET /api/artifacts/<id>`: the viewer may fork it. */
  may_fork?: boolean;
  /** Whether this browser may share it on a hosted Clax (its Share), as its sharing route answers it; false on a local daemon. */
  may_share?: boolean;
  /** Started from a brief in a person's browser: who, by display name. */
  brief?: { by: string };
  /** The tags it carries, sorted by name (docs/contract.md "Tags"). */
  tags?: TagRef[];
  /** From `GET /api/artifacts/<id>` and the bootstrap: the viewer may set its tags. */
  may_tag?: boolean;
  /** From the same: the viewer may resolve its threads, and so send them while its Comments switch is off. */
  may_resolve?: boolean;
  /** From `GET /api/artifacts/<id>` and the bootstrap: the viewer may edit it (publish its versions). */
  may_edit?: boolean;
  /** From `GET /api/artifacts/<id>` and the bootstrap: its Comments switch; false, nobody may comment on it. */
  comments?: boolean;
  /** From the same: how many live forks it has. */
  forks?: number;
  /** From the same: null when no version carries an app bundle, else its newest bundle's
   * artifact version and release, how many installs it has, who published that bundle and who
   * owns the artifact. */
  app?: AppInfo | null;
  /** From `GET /api/artifacts/<id>` and the bootstrap: the declaration in
   * force, the part of `capabilities` approved for the current version. */
  capabilities_in_force?: Record<string, unknown> | null;
  /** From the same: the daemon says this viewer may approve the declaration
   * (on a local daemon the owner alone, on a hosted one the page's maker;
   * never an agent). */
  may_approve?: boolean;
  /** From the same: what the current version declares that waits for approval, null for nothing. */
  pending_capabilities?: PendingCapabilities | null;
  /** From `GET /api/artifacts/<id>` and the bootstrap: the Content-Security-Policy Clax sends on its own
   * content, `self` or `unrestricted`. */
  content_security_policy?: ContentSecurityPolicy;
  /** From `GET /api/artifacts/<id>` on a hosted Clax, for whoever administers it (never a draft's): whether Clax
   * counts visits to its site, `on` or `off`. Absent elsewhere. */
  analytics?: "on" | "off";
};
/** The Content-Security-Policy Clax sends on an artifact's own content: one that holds its pages to their own
 * site (`self`, every artifact's at first), or no source restrictions (`unrestricted`): its pages then load code
 * from, and send what they read to, any site. */
export type ContentSecurityPolicy = "self" | "unrestricted";
/** What a version declares that waits for approval: gated capability names,
 * hosts `net` has not approved, the IDs of the claxen in `frame.sites` not
 * approved (`frames`; a daemon before it sends none), and the digest of the
 * declaration shown, which an approval must name. */
export type PendingCapabilities = { version: number; capabilities: string[]; hosts: string[]; frames?: string[]; declaration_sha256: string };
/** A person as an app's header names them: their name, their GitHub login
 * when they have one, and their public ID (null when they have none), which
 * alone tells two people apart. */
/** An author as an app's byline names them; `known` false for one never
 * recorded (from before authors were required), never the owner. */
export type PersonCard = { name: string; login: string | null; public_id?: string | null; known?: boolean };
export type AppInfo = { version: number; bundle_version: number; installs: number; published_by: PersonCard; owner: PersonCard };
/** A tag as an artifact carries it; `colour` is a palette key (`view/tags-model.ts`). */
export type TagRef = { id: string; name: string; colour: string };
export type ForkedFrom = { artifact_id: string; version: number; title: string | null };
/** An artifact's people and agents. `agents` is ordered live first, then
 * most recently active; `live` means a send can reach it. An agent carries
 * its name, which it shows as, and its person (`owner` for the owner's
 * agents) from daemons that name agents (spec
 * 2026-10-08-multi-agent-multi-person §10, §11). A live agent on
 * `GET /api/artifacts/<id>` also carries `wakes`, for the owner and the
 * agent's own person: whether a comment sent to it wakes it while it is
 * idle (false: it sees comments only when it next acts; "unsure": only
 * through a Claude Code channel, which Claude Code does not confirm). */
export type Participants = { people: { public_id: string; display_name: string | null; seen: number | null }[]; agents: { handle: string; harness: string; live: boolean; name?: string | null; person?: CardPerson;
  /** Another Clax's session (signed in by device code): whose Clax it relays from, "Alex's Clax". */
  via?: string; wakes?: boolean | "unsure";
  /** When its session started; absent for another Clax's relayed agent and from older daemons. */
  started_at?: string;
  /** Its session's branch: sent only to the agent's own person (the owner for the owner's agents). */
  branch?: string;
  /** Clax's own agent, ClaxBot (spec 2026-10-21-claxbot §6.4), which the
   * Send menu lists first, live or not, under `line`: its availability;
   * `unavailable` says why it is not live. */
  builtin?: boolean; line?: string; unavailable?: "no_flag" | "no_credits" | "not_configured" | "model_not_priced" | null }[] };
export type AttentionSummary = { addressed: string[]; addressed_v: number | null; new_replies: string[]; open_in: string[]; seen: number | null };
export type Attention = AttentionSummary & { looked: Record<string, string> };
/** `sha256`: the file's lowercase hex SHA-256; absent on versions written before content hashes. */
export type FileMeta = { content_type: string; size: number; sha256?: string };
export type Version = {
  artifact_id: string; n: number; label: string | null; created_at: string; files: Record<string, FileMeta>;
  /** The publishing session's agent handle and harness, and its name where it has one. */
  agent?: string | null; agent_harness?: string | null; agent_name?: string | null;
  /** `sha256:` and the hex SHA-256 of the file manifest; `null` on versions written before content hashes. */
  content_sha256?: string | null;
  /** The agent's note on what changed; the IDs of the threads this version addresses. */
  note?: string | null; addresses?: string[];
};

/** Every live artifact; with `only`, that artifact alone, or none when it is not live. */
export async function listArtifacts(only?: string, init?: RequestInit): Promise<Artifact[]> {
  return (await json<{ artifacts: Artifact[] }>(await (init ? fetch(only ? `/api/artifacts?artifact=${only}` : "/api/artifacts", init) : fetch(only ? `/api/artifacts?artifact=${only}` : "/api/artifacts")))).artifacts;
}
/** With the viewer cookie, the answer also carries the viewer's `attention`. */
export async function getArtifact(id: string, init?: RequestInit): Promise<{ artifact: Artifact; versions: Version[]; attention?: Attention }> {
  return json(await (init ? fetch(`/api/artifacts/${id}`, init) : fetch(`/api/artifacts/${id}`)));
}

/** This viewer's attention on every live artifact (with `only`, on that one
 * artifact, or none when it is not live); {} without a viewer, null on failure. */
export async function getAttention(only?: string): Promise<Record<string, AttentionSummary> | null> {
  try { const r = await fetch(`/api/viewers/me/attention${only ? `?artifact=${only}` : ""}`); return r.ok ? (await r.json()).artifacts : null; } catch { return null; }
}
let tokenPromise: Promise<string | null> | null = null;
const tokenHeard = new Set<() => void>();
let tokenFailed = false;
/** Whether the last token request failed rather than answered (a null
 * from `getToken` then says nothing of whether the browser is the owner's). */
export const tokenUnsure = () => tokenFailed;
/** Calls `fn` each time a token request answers with the token after an
 * earlier one failed: only then did this page gain the events cookie. */
export const onToken = (fn: () => void) => { tokenHeard.add(fn); };
/** The write token, served only to a browser of the owner's: on a local
 * daemon one holding an owner browser session (a login link a token
 * holder made, `clax open`), on a hosted daemon the owner's signed-in
 * browser, as a shell token (`cxo_…`) that stands for it; null for anyone
 * else (401 or 403). A local daemon's refusal of a browser that holds no
 * credential at all (401 `no_credential`) has by then shown how to open
 * Clax from the terminal: the page's `proofFetch` does so for every API
 * call. */
export function getToken(): Promise<string | null> {
  if (!tokenPromise) {
    const p: Promise<string | null> = fetch("/api/token").then(async r => {
      if (r.ok) {
        const t = (await r.json()).token as string;
        if (tokenFailed) { tokenFailed = false; for (const f of tokenHeard) f(); }
        return t;
      }
      if (r.status === 403 || r.status === 401) return null;
      throw new Error(`token request failed: ${r.status}`);
    }).catch(() => {
      tokenFailed = true;
      if (tokenPromise === p) tokenPromise = null;
      return null;
    });
    tokenPromise = p;
  }
  return tokenPromise;
}
/** One agent as `GET /api/agents` lists it: another person's agent has no
 * handle there, only its name. `person` is its person's public ID; null for
 * the owner's agents. */
export type ListedAgent = { handle: string | null; name: string | null; person: string | null; live: boolean; harness?: string | null; builtin?: boolean; state?: string };
export async function patchArtifact(id: string, patch: Partial<Pick<Artifact, "title" | "description" | "icon" | "pinned">>, token: string): Promise<Artifact> {
  return (await json<{ artifact: Artifact }>(await fetch(`/api/artifacts/${id}`, { method: "PATCH", headers: { "content-type": "application/json", authorization: `Bearer ${token}` }, body: JSON.stringify(patch) }))).artifact;
}
export async function deleteArtifact(id: string, token: string): Promise<void> {
  await json<unknown>(await fetch(`/api/artifacts/${id}`, { method: "DELETE", headers: { authorization: `Bearer ${token}` } }).then(r => (r.status === 204 ? new Response("{}") : r)));
}

export type SampleLimits = { maxPromptBytes: number; images?: { maxCount: number; maxInputBytes: number; mediaTypes: string[] }; tools?: { maxCount: number } };
/** `GET /api/artifacts/<id>/sample` with the token: whether this daemon samples for the artifact, and today's count. */
export type SampleStatus = { available: boolean; provider: string | null; limits: SampleLimits; calls_today: number; daily_call_cap: number | null };

// Agent questions and the owner's inbox (spec
// 2026-10-06-agent-questions-and-inbox §5, §7.6, §8; docs/contract.md "Agent
// questions", "The inbox"). Owner only. Every string in these shapes is
// agent text or derived from it: untrusted, rendered as text. Their
// fetchers live with the lazily loaded question module (`q/api.ts`).

/** One option of a choice question. */
export type QOption = { label: string; description?: string; preview?: string; recommended?: boolean };
/** One question: `options` is empty for a free-text question. */
export type QuestionSpec = { question: string; header: string; options: QOption[]; multi_select: boolean; other: boolean };
/** The person's answer to one question: one or more labels and/or the "Other" text. */
export type QAnswer = { selected: string[]; text: string | null };
/** The answer body: one entry per question, in order. */
export type AnswerBody = { answers: QAnswer[] };
/** The asking agent; `project` is the last component of its working
 * directory; `name` its agent name (spec 2026-10-08 §11), when it has one. */
export type QAgent = { handle: string; harness: string; project: string | null; name?: string | null;
  /** Another Clax's agent: whose Clax it asks from, "Alex's Clax". */
  via?: string;
  /** Inbox items: its person's public ID (null: the owner's) and name, and whether it is the recipient's own person's agent (spec 2026-10-08 §11). */
  person?: string | null; person_name?: string; own?: boolean };
export type QuestionStatus = "open" | "answered" | "declined" | "released" | "withdrawn";
/** The question view, as every owner route and `question` event gives it. */
export type QuestionView = {
  id: string; agent: QAgent | null;
  /** The artifact or live page it is about; null for none, or when deleted. */
  artifact: { id: string; title: string; kind: string } | null;
  /** `hook` is a mirrored `AskUserQuestion`. */
  source: "ask" | "hook"; status: QuestionStatus;
  questions: QuestionSpec[]; answers: QAnswer[] | null;
  answered_via: "shell" | "extension" | "cli" | "terminal" | null;
  created_at: string; closed_at: string | null;
  /** On a local daemon, its copy on a remote (linked questions); absent or null for none. */
  linked?: QuestionLink | null;
  /** The thread of `artifact` it was asked in (`open`: not resolved); null for none or a deleted one. */
  thread: { id: string; open: boolean } | null;
  /** An in-terminal question: the agent is asking in the terminal (or in chat); it takes no answer here. */
  in_terminal: boolean;
  /** The person chose Ask me here on the in-terminal question. */
  pulled: boolean;
};
/** Where a question's copy on a remote stands: `pending` until the remote
 * acknowledged it, `failed` when it was not sent (Retry); `answered_there`
 * when the remote's answer or decline closed it. */
export type QuestionLink = {
  remote_id: string; remote: string; remote_origin: string; url: string;
  sent: boolean; state: "pending" | "failed" | null; error: string | null;
  answered_there: boolean; unlinked: boolean;
};

export type InboxKind = "reply" | "version" | "published" | "question" | "finished" | "approval" | "connection" | "ended" | "push" | "remote_request" | "queue_request" | "access";
/** An `access` item's: the report queue its reader was added to (its name
 * now, null once it is gone), at which role, and who added them (by name;
 * null when they have none). */
export type InboxAccess = { queue_id: string; queue_name: string | null; role: "admin" | "triage"; by: string | null };
/** A `connection` item's grant: a request waiting for the owner, or a
 * machine that connected with an invite (`person` once it has one). */
export type InboxConnection = {
  id: string; status: string; via: "invite" | "request";
  client: { name: string; key: string | null; peer_ip: string };
  person: { public_id: string; display_name: string | null } | null;
};
/** A person as an approval card names them: `owner` when it is the
 * owner, who is named "The owner" until they choose a name. */
export type CardPerson = { public_id: string | null; name: string; owner?: boolean };
/** A comment an approval would let through: `by_agent` when an agent of
 * its author wrote it. */
export type HeldComment = { id: string; body: string; created_at: string; author_name: string | null; by_agent: boolean };
/** What an approval request holds: its thread's comments by the author, or,
 * outside threads, what the author holds at the page (its title and
 * description, files, data paths and uploads). */
export type HeldContent =
  | { thread: { id: string; status: string } | null; comments: HeldComment[] }
  | { title: string | null; description: string | null; files: string[]; docs: string[]; assets: { id: string; content_type: string; size: number }[] };
/** An `approval` item's card (spec 2026-10-08-multi-agent-multi-person
 * §9.5): the request (its author, the agent it is for, its page and
 * thread, how much waits, its state and the scope it was approved at),
 * the withheld content itself, and, for a page's send, the page's authors
 * and the viewer whose browser ran it. */
export type InboxApproval = {
  id: string; approver: string | null; author: CardPerson; artifact_id: string; thread_id: string | null;
  agent: { handle: string | null; name: string; harness: string; live: boolean } | null;
  cause: string; count: number; status: "open" | "approved" | "declined" | "withdrawn";
  scope: "thread" | "artifact" | "everywhere" | null;
  created_at: string; updated_at?: string; decided_at: string | null;
  content: HeldContent;
  via_page: { authors: CardPerson[]; viewer: CardPerson } | null;
};
/** A thread an item names; `summary` and `status` are null when it is gone. */
export type InboxThread = { id: string; summary: string | null; status?: string | null };
/** A connection request (spec 2026-10-29-remote-instances §3): the Clax
 * instance an agent asks the owner to connect (`origin`, `name`), what it
 * wanted to read there (`url`) and why (`reason`), how the request stands
 * (`status`: `open`, `connected`, `dismissed`, `muted` or `expired`; null
 * once gone) and how many agents asked. */
export type InboxRemoteRequest = {
  id: string; origin: string; name: string; url: string | null; reason: string | null;
  status: "open" | "connected" | "dismissed" | "muted" | "expired" | null;
  remote_id: string | null; expires_at: string | null; askers: number;
};
/** An agent's request for a report queue, addressed to its approver
 * (`GET /api/queue-requests`): the queue it would make (`name`, the
 * `origins` it would accept reports from, what its reporters see) and the
 * agent's `note`; who asked (`agent`, as text: its harness or its
 * machine's name) and the approver (`person`, their public ID; null for
 * the owner); how it stands (`pending` until approved, denied, cancelled
 * when the agent's access ended, or expired), and once approved the
 * queue it made (`queue_id`). */
export type QueueRequest = {
  id: string; status: "pending" | "approved" | "denied" | "cancelled" | "expired";
  name: string; origins: string[]; reporters_see: "own" | "all"; note: string | null;
  agent: string; person: string | null;
  created_at: string; expires_at: string; decided_at: string | null;
  queue_id: string | null;
};

/** The inbox item view. Each kind fills its own field (`reply` also fills
 * `thread`); a source's text fields are null when `gone`. `seq` orders items
 * (higher is newer) and is the cursor and a bulk mark's `upto`. */
export type InboxItem = {
  id: string; seq: number; kind: InboxKind; read: boolean; created_at: string;
  agent: QAgent | null;
  /** `title` and `kind` are null when the artifact is deleted. */
  artifact: { id: string; title: string | null; kind: string | null; page_url: string | null } | null;
  thread: InboxThread | null;
  reply: { comment_id: string; body: string | null; addressed: boolean } | null;
  version: { n: number; note: string | null; addressed: InboxThread[] } | null;
  published: { description: string | null } | null;
  question: QuestionView | null;
  work: { message: string | null; threads: InboxThread[] } | null;
  /** `connection`, `approval` and `ended` items only. */
  /** `connection`: null once the request is gone. */
  connection?: InboxConnection | null;
  /** `approval`: its card, or its ID alone once the request is gone. */
  approval?: InboxApproval | { id: string };
  /** `ended`: what the agent's end cleaned up; `text` is the note's line
   * ("clax-claude ended · released 2 threads · withdrew 1 question"). */
  ended?: InboxEnded | null;
  /** `push`: an automatic push of local version `n` that the public Clax at
   * `origin` refused, its code and message, and the public copy's `url`. */
  push?: { n: number | null; origin: string | null; code: string | null; message: string | null; url: string | null };
  /** `remote_request`: an agent asks the owner to connect another Clax. */
  remote_request?: InboxRemoteRequest;
  /** `queue_request`: an agent asks the reader for a report queue; null once the request is gone. */
  queue_request?: QueueRequest | null;
  /** `access`: the reader was added to a report queue. */
  access?: InboxAccess;
  gone: boolean;
  /** Where opening the item leads (a path on the daemon). */
  url: string;
  /** On a local daemon, an item on a thread linked to a remote: its name,
   * whether the link ended, and a reply's author there (`Ada (on clax.dev)`). */
  linked?: { remote: string; unlinked: boolean; author: string | null };
};
/** An `ended` item's note (spec 2026-10-08 §14, M25). */
export type InboxEnded = {
  name: string | null;
  reason: "exit" | "idle" | "revoked" | "person";
  text: string;
  questions: number;
  requests: number;
  /** The open threads it released; `title` is null once the page is gone. */
  threads: { id: string; artifact_id: string; title: string | null; url: string }[];
};
/** One agent of the inbox's agent strip (`GET /api/inbox?group=agent`,
 * spec 2026-10-08-multi-agent-multi-person §13): its unread items for the
 * caller and, while it waits on the caller, since when and on how many
 * open questions and approval requests. */
export type StripAgent = {
  handle: string; name: string | null; harness: string; live: boolean; unread: number;
  /** Its person's public ID (null: the owner's) and name, and whether it is the caller's own person's agent. */
  person?: string | null; person_name?: string; own?: boolean;
  /** Another Clax's agent: whose Clax it relays from, "Ada's Clax". */
  via?: string;
  blocked: { since: string; questions: number; approvals: number } | null;
  /** For a live agent, whether a comment sent to it wakes it while idle. */
  wakes?: boolean | "unsure" | null;
};
/** One agent as `GET /api/agents` lists it (§13): another person's agent
 * by `name`, `person`, `live`, `state` and `since` alone. */
export type RosterAgent = {
  handle: string | null; name: string | null; person: string | null; live: boolean;
  state: "waiting" | "working" | "idle" | "ended"; since: string | null;
  blocked: { since: string; questions: number; approvals: number } | null;
};
/** One page of `GET /api/inbox`; `total` is present when the query filters. */
export type InboxPage = { items: InboxItem[]; next_cursor: string | null; unread: number; total?: number | "10000+" };
/** One group of `GET /api/inbox?group=artifact`: the artifact its items
 * are about (null for the group of items about none), how many match and
 * how many of those are unread, its newest match's time, its newest
 * matches, and the `before` of the rest (listed with `artifact=<ID>`, or
 * `artifact=none`). `artifact_id` keys it: the artifact's ID, null for none. */
export type InboxGroup = { artifact_id: string | null; artifact: InboxItem["artifact"]; total: number; unread: number; newest_at: string; items: InboxItem[]; next_cursor: string | null };
/** One page of `GET /api/inbox?group=artifact`, newest group first. */
export type InboxGroupPage = { groups: InboxGroup[]; next_cursor: string | null; unread: number; total?: number | "10000+" };
/** `GET /api/inbox/summary`: open questions oldest first, the five newest unread other items. */
export type InboxSummary = { unread: number; questions: QuestionView[]; latest: InboxItem[] };
/** The inbox page's search: text (`q`), kinds, an artifact ID, an agent
 * (harness or handle), dates (`YYYY-MM-DD` or RFC 3339), and read state. */
/** `tag`: only items about artifacts carrying every tag named (match all). */
export type InboxFilter = { q?: string; kind?: InboxKind[]; artifact?: string; agent?: string; since?: string; until?: string; read?: "unread" | "read" | "all"; tag?: string[] };

// People (spec 2026-10-08-multi-agent-multi-person §6, §7.4, §9, §17). The
// owner's and a connected person's People page reads these; its fetchers
// load with the page (`people/api.ts`). Names are people's and agents'
// text: untrusted, rendered as text.

/** A GNAP access object (§7.1): `locations` are `*`, `own`, artifact IDs
 * (and, in computed rights, `own:<id>`); `level` is the db level. */
export type Access = { type: string; actions: string[]; locations?: string[]; level?: string };
/** A rights array: what any one access object allows. */
export type Rights = Access[];
/** A connected machine (a grant), as the owner and its person see it. */
export type PeopleGrant = {
  id: string; status: string; via: string;
  /** `key` is the key's fingerprint (`SHA256:…`). */
  client: { name: string; key: string | null; peer_ip: string };
  person: { public_id: string; display_name: string | null } | null;
  /** A machine of the owner's. */
  owner: boolean;
  narrow: Rights | null;
  created_at: string; decided_at: string | null; last_used_at: string | null; ended_at: string | null; ended_by: string | null;
};
/** A live agent with its narrowing, elevation and effective rights;
 * `grant_id` and `rights` are null for an agent of the daemon's own
 * machine, which rights do not limit. */
/** One granter's elevation of an agent: the owner's, or an artifact
 * creator's on what they created (spec 2026-10-08 §7.2, O11). */
export type PeopleElevation = { granter: { public_id: string | null; name: string; owner: boolean }; access: Rights; created_at: string; version?: string };
/** An agent as People lists it: `elevate` is the owner's elevation,
 * `elevations` every granter's, the owner's first. */
export type PeopleAgent = {
  handle: string; name: string; harness: string; person: string | null; grant_id: string | null; started_at: string;
  narrow: Rights | null; elevate: Rights | null; elevations?: PeopleElevation[]; rights: Rights | null;
};
/** A person as the owner's People lists them; `revoked_at` once revoked. */
export type PeopleGitHub = { id: number; login: string; avatar_url: string | null; blocked_at: string | null };
/** An identity a person signs in with: its connection's ID (`github`,
 * `bluesky`) and handle, as its last sign-in left it. */
export type PeopleIdentity = { connection: string; handle: string | null; blocked_at: string | null };
export type PeoplePerson = {
  public_id: string; display_name: string | null; revoked_at: string | null;
  rights: Rights; grants: PeopleGrant[]; agents: PeopleAgent[];
  /** Their live approvals of the owner's content (O12). */
  approvals_of_yours?: PeopleApproval[];
  /** The GitHub account they sign in with, on a hosted daemon. */
  github?: PeopleGitHub | null;
  /** Every identity they sign in with, of any connection, GitHub's first. */
  identities?: PeopleIdentity[];
  /** How much they made: counts, never which. */
  made?: PeopleMade;
};
/** A person's live artifacts, and the bytes of those artifacts' assets. */
export type PeopleMade = { artifacts: number; asset_bytes: number };
/** `GET /api/people/me/raises`: the caller's own raises; with `?artifact=`,
 * whether they created it, what they may give there, and the handles of
 * its agents a raise reaches. */
export type PeopleRaises = {
  creator: boolean | null; holds: Rights | null; raisable: string[] | null;
  raises: { agent: { handle: string; name: string; person: string | null; live: boolean }; access: Rights; version: string }[];
};
/** `GET /api/people/me`: the caller, their machines and their live agents. */
export type PeopleMe = {
  person: { public_id: string | null; display_name: string | null; owner: boolean; rights: Rights };
  grants: PeopleGrant[]; agents: PeopleAgent[];
};
/** `GET /api/people`: everyone, and the `*unconnected` switch (§9.6). */
export type PeopleList = { people: PeoplePerson[]; unconnected: { on: boolean; approval_id: string | null } };
export type PeopleInvite = {
  id: string; person: { public_id: string | null; display_name: string | null }; owner: boolean;
  created_at: string; expires_at: string; used_at: string | null; grant_id: string | null; revoked_at: string | null;
};
/** A new invite: `command` carries its code, shown this once. A hosted
 * daemon's invite is a link (`url`, which `command` repeats) opened in the
 * person's browser. */
export type NewInvite = { id: string; command: string; url?: string; expires_at: string; person: { public_id: string | null; display_name: string | null } };
/** An approval: `approver`'s agents may see `author`'s content at `scope`;
 * `author.owner` when the author is the owner; `artifact_title` is its
 * page's title while the page is live. */
export type PeopleApproval = {
  id: string; approver: string | null; author: { public_id: string | null; name: string; owner?: boolean };
  scope: "thread" | "artifact" | "everywhere"; artifact_id: string | null; artifact_title?: string | null; thread_id: string | null;
  created_at: string; created_via: string; request_id: string | null;
};
/** An approval request, never with the withheld content. */
export type PeopleRequest = {
  id: string; author: { public_id: string; name: string; owner?: boolean }; artifact_id: string; thread_id: string | null;
  agent: { handle: string | null; name: string; harness: string; live: boolean } | null;
  cause: string; count: number; status: string; created_at: string;
};
