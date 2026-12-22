// HTTP client for the Clax daemon's REST API.
//
// Requests go through node:http rather than fetch because fetch cannot bound
// connection setup separately from the whole request.
import { randomUUID } from "node:crypto";
import { request as httpRequest, type IncomingHttpHeaders } from "node:http";
import { currentCall, type ToolCallReport } from "./calls.ts";
import { encodeHeader, type GitField } from "./git.ts";
import { BACKOFF_S, clockSkewMessage, credentialFileName, daemonOffset, learnOffset, MAX_RESPONSE_BYTES, SESSION_SECRET_HEADER, SessionFiles, signedHeaders, type Remote, type SessionCredential } from "./remote.ts";

/** Deadline for ordinary requests. */
export const REQUEST_TIMEOUT_MS = 30_000;
/** Deadline for publishes and asset uploads. */
export const PUBLISH_TIMEOUT_MS = 120_000;
/** Deadline for ending the session, so a hung daemon cannot hold up the harness. */
export const END_TIMEOUT_MS = 3_000;
/** Deadline for establishing a connection; a live daemon on loopback accepts at once. */
export const CONNECT_TIMEOUT_MS = 2_000;
/** Deadline for a tool call's report, sent in the background. */
export const REPORT_TIMEOUT_MS = 3_000;
/** Most IDs each list of one `POST /api/sessions/<sid>/feedback/ack` names
 * (the daemon's `MAX_ACK_IDS`). */
export const MAX_ACK_IDS = 500;
/** The channel the extension names on every request (`x-clax-via`, spec
 * 2026-10-06-toolpath-audit-design §6.9). */
export const VIA = "pi";

/** Why a daemon call failed:
 * - `unreachable`: no connection (refused, not established within the connect
 *   timeout, or dropped before a response);
 * - `timeout`: connected, but the request did not complete within its deadline,
 *   so a write may or may not have taken effect;
 * - `bad_response`: a success status with a body that is not the expected JSON;
 * - `api`: an error status; `error` is the body's `error` object (`code`,
 *   `message`, and any extra fields such as `current`). */
export type ClientErrorKind = "unreachable" | "timeout" | "bad_response" | "api";

export class ClientError extends Error {
  constructor(
    readonly kind: ClientErrorKind,
    message: string,
    readonly status = 0,
    readonly error: Record<string, unknown> = {},
  ) {
    super(message);
    this.name = "ClientError";
  }
}

/** Where a daemon answers: `base` (`http://127.0.0.1:<port>`) for API calls,
 * `browserBase` (`http://localhost:<port>`) for URLs shown to the person, and
 * its bearer token. */
export interface Endpoint {
  base: string;
  browserBase: string;
  token: string;
}

/** The body of `POST /api/sessions`. */
export interface Registration {
  harness: string;
  harness_session_id: string | null;
  cwd: string;
  pid: number;
  parent_pid: number;
  /** Pi's session file, the session's transcript; left out when Pi has
   * none (an older daemon ignores it). */
  transcript_path?: string;
  /** The repository and branch of `cwd` (spec §11), which name the
   * session; left out outside a repository. */
  repo?: string;
  branch?: string;
}

/** A harness session as the daemon reports it. */
export interface Session {
  id: string;
  harness: string;
  harness_session_id: string | null;
  cwd: string;
  pid: number | null;
  parent_pid: number | null;
  started_at: string;
  last_seen_at: string;
  ended_at: string | null;
  /** The agent's name (spec §11). */
  name?: string | null;
}

export interface RawResponse {
  status: number;
  headers: IncomingHttpHeaders;
  body: Buffer;
}

/** A failed attempt, and whether a refresh may cure it: the connection was not
 * established (so the request was never sent), the token was refused, or the
 * session was ended under the client (`unknown_session`). */
class Failure {
  constructor(readonly error: ClientError, readonly refreshable: boolean) {}
}

interface RequestOptions {
  method: string;
  headers?: Record<string, string>;
  body?: Buffer | string;
  timeoutMs?: number;
  /** Cancels the request; a cancelled request fails `unreachable` and is not retried. */
  signal?: AbortSignal;
  /** The most bytes the body may hold; a longer one fails `bad_response`. */
  maxBytes?: number;
}

/** Sends one request. Transport failures reject with a [`Failure`]: a request
 * cancelled through `opts.signal` is `unreachable` and not retried, a
 * connection that was never established is `unreachable` and refreshable, a
 * request past its deadline is `timeout`, anything else (such as a connection
 * dropped mid-request) is `unreachable` but not retried, since the request may
 * have taken effect. Proxies are never used. `path` (with its query) goes
 * to the daemon at `base` (`http://<host>[:<port>]`) exactly as given. */
function send(base: string, path: string, opts: RequestOptions): Promise<RawResponse> {
  const url = `${base}${path}`;
  const deadline = AbortSignal.timeout(opts.timeoutMs ?? REQUEST_TIMEOUT_MS);
  const signal = opts.signal ? AbortSignal.any([deadline, opts.signal]) : deadline;
  return new Promise<RawResponse>((resolve, reject) => {
    let connected = false;
    let connectTimer: NodeJS.Timeout | undefined;
    const fail = (e: unknown) => {
      clearTimeout(connectTimer);
      const msg = e instanceof Error ? e.message : String(e);
      if (opts.signal?.aborted) reject(new Failure(new ClientError("unreachable", "request cancelled"), false));
      else if (deadline.aborted) reject(new Failure(new ClientError("timeout", `request to ${url} timed out`), false));
      else if (!connected) reject(new Failure(new ClientError("unreachable", `${url}: ${msg}`), true));
      else reject(new Failure(new ClientError("unreachable", `${url}: ${msg}`), false));
    };
    // The path goes out as given, never normalized: a signed request
    // signs it as sent.
    const u = new URL(base);
    const target = { protocol: u.protocol, hostname: u.hostname.replace(/^\[|\]$/g, ""), port: u.port, path: path || "/" };
    // A body always names its length: Node sends a DELETE's body neither
    // chunked nor with one, which a server reads as the next request.
    const headers = opts.body === undefined || opts.headers?.["content-length"] !== undefined
      ? opts.headers
      : { ...opts.headers, "content-length": String(Buffer.byteLength(opts.body)) };
    const req = httpRequest({ ...target, method: opts.method, headers, signal }, res => {
      const chunks: Buffer[] = [];
      let size = 0;
      res.on("data", (c: Buffer) => {
        size += c.length;
        if (opts.maxBytes !== undefined && size > opts.maxBytes) {
          req.destroy();
          clearTimeout(connectTimer);
          reject(new Failure(new ClientError("bad_response", `the body is over ${opts.maxBytes} bytes`), false));
          return;
        }
        chunks.push(c);
      });
      res.on("error", fail);
      res.on("end", () => {
        if (!res.complete) return fail(new Error("connection closed mid-response"));
        resolve({ status: res.statusCode ?? 0, headers: res.headers, body: Buffer.concat(chunks) });
      });
    });
    req.on("socket", socket => {
      if (!socket.connecting) {
        connected = true;
        return;
      }
      connectTimer = setTimeout(
        () => req.destroy(new Error(`not connected within ${CONNECT_TIMEOUT_MS} ms`)),
        CONNECT_TIMEOUT_MS,
      );
      socket.once("connect", () => {
        connected = true;
        clearTimeout(connectTimer);
      });
    });
    req.on("error", fail);
    req.end(opts.body);
  });
}

/** The `error` object of a refusal `res`. */
function errorOf(res: RawResponse): Record<string, unknown> {
  try {
    const body = JSON.parse(res.body.toString("utf8"));
    if (body && typeof body.error === "object" && body.error !== null && !Array.isArray(body.error)) return body.error;
  } catch { /* not JSON */ }
  return { code: "http_error", message: `daemon answered HTTP ${res.status}` };
}

/** Resolves once `signal` aborts (never without one). */
function abortOf(signal: AbortSignal | undefined): Promise<void> {
  return new Promise<void>(done => {
    if (!signal) return;
    if (signal.aborted) return done();
    signal.addEventListener("abort", () => done(), { once: true });
  });
}

/** The failure of a request cancelled through its signal, as [`send`] fails it. */
const cancelled = () => new Failure(new ClientError("unreachable", "request cancelled"), false);

/** Waits `ms` (with `r`'s sleep when it has one), or until `signal` aborts. */
async function pause(r: Remote, ms: number, signal: AbortSignal | undefined): Promise<void> {
  if (r.sleep) return Promise.race([r.sleep(ms), abortOf(signal)]);
  let timer: NodeJS.Timeout | undefined;
  await Promise.race([new Promise<void>(done => { timer = setTimeout(done, ms); }), abortOf(signal)]);
  clearTimeout(timer);
}

/** Sends a request to the remote daemon `r` (spec §6.6): signed now, and
 * signed anew for each retry: one on `stale_request`, after learning the
 * daemon's clock from its `Date`; three on `limit_reached` (429) and
 * `busy` (503), after 1, 2 and 4 s with up to a quarter more, a wait
 * `opts.signal` cuts short (the request then fails cancelled). At most
 * [`MAX_RESPONSE_BYTES`] of an answer are read. A `stale_request` whose
 * `Date` is further off than a signature may be moved answers 401
 * `clock_skew`, saying so, as the Rust clients do. */
export async function sendRemote(r: Remote, path: string, opts: RequestOptions): Promise<RawResponse> {
  const body = opts.body === undefined ? Buffer.alloc(0) : Buffer.isBuffer(opts.body) ? opts.body : Buffer.from(opts.body, "utf8");
  const maxBytes = Math.min(opts.maxBytes ?? MAX_RESPONSE_BYTES, MAX_RESPONSE_BYTES);
  let staleRetried = false;
  let backoffs = 0;
  for (;;) {
    const headers = signedHeaders(r, opts.method, path, body, opts.headers ?? {});
    const res = await send(r.config.url, path, { ...opts, headers, body, maxBytes });
    if (res.status !== 401 && res.status !== 429 && res.status !== 503) return res;
    const code = errorOf(res).code;
    if (res.status === 401 && code === "stale_request" && !staleRetried) {
      staleRetried = true;
      if (learnOffset(r, res.headers.date)) continue;
      const o = daemonOffset(res.headers.date);
      if (o === undefined) return res;
      return { status: 401, headers: res.headers, body: Buffer.from(JSON.stringify({ error: { code: "clock_skew", message: clockSkewMessage(o) } })) };
    }
    if (((res.status === 429 && code === "limit_reached") || (res.status === 503 && code === "busy")) && backoffs < BACKOFF_S.length) {
      const ms = BACKOFF_S[backoffs++]! * 1000;
      await pause(r, ms + Math.random() * ms / 4, opts.signal);
      if (opts.signal?.aborted) throw cancelled();
      continue;
    }
    return res;
  }
}

/** Whether a refusal says the session a request named is not the
 * client's to name any more, so registering again may cure it: the
 * session ended under it (400 `unknown_session`), or a remote daemon
 * refused its proof (401 `invalid_session_proof`, spec 2026-10-08 §6.8). */
function sessionRefused(status: number, error: Record<string, unknown>): boolean {
  return (status === 400 && error.code === "unknown_session") || (status === 401 && error.code === "invalid_session_proof");
}

/** Sends a request to `base` (or, for a remote daemon, signed to it); a
 * non-success status becomes an `api` failure carrying the body's `error`
 * object, refreshable when the local daemon refused its token (401), or
 * the session it named is not its to name ([`sessionRefused`]). */
async function attempt(base: string, path: string, opts: RequestOptions, remote?: Remote): Promise<RawResponse> {
  const res = remote ? await sendRemote(remote, path, opts) : await send(base, path, opts);
  if (res.status >= 200 && res.status < 300) return res;
  const error = errorOf(res);
  const refreshable = (res.status === 401 && !remote) || sessionRefused(res.status, error);
  throw new Failure(new ClientError("api", `HTTP ${res.status}: ${JSON.stringify(error)}`, res.status, error), refreshable);
}

function bodyJson(res: RawResponse): any {
  if (res.status === 204) return {};
  try {
    return JSON.parse(res.body.toString("utf8"));
  } catch (e) {
    throw new ClientError("bad_response", e instanceof Error ? e.message : String(e));
  }
}

function sessionOf(res: any): Session {
  const s = res?.session;
  if (!s || typeof s.id !== "string") throw new ClientError("bad_response", "session: missing");
  return s as Session;
}

/** A GET of `path` from the daemon at `base` with a 1 s deadline: true when it answers with a success status. */
export async function probe(base: string, path: string): Promise<boolean> {
  try {
    const res = await send(base, path, { method: "GET", timeoutMs: 1_000 });
    return res.status >= 200 && res.status < 300;
  } catch {
    return false;
  }
}

/** `fallback` ms, or less when `deadline` (epoch ms) comes sooner; at least 1. */
function remaining(deadline: number | undefined, fallback: number): number {
  return deadline === undefined ? fallback : Math.max(1, Math.min(fallback, deadline - Date.now()));
}

/** A request path, or a function giving it per attempt (for paths naming the
 * session, which a refresh may replace). */
type Path = string | (() => string);

/** Finds (and, for `refresh`, may start) the daemon. */
export type Find = () => Promise<Endpoint>;

/** Percent-encodes every byte of `path` outside the RFC 3986 unreserved set,
 * keeping `/` as the segment separator. */
export function encodePath(path: string): string {
  let out = "";
  for (const b of Buffer.from(path, "utf8")) {
    const c = String.fromCharCode(b);
    out += /[A-Za-z0-9\-._~/]/.test(c) ? c : `%${b.toString(16).toUpperCase().padStart(2, "0")}`;
  }
  return out;
}

/** What a failed request saw: the endpoint and session it was sent with. A
 * refresh is skipped when the client has since moved on from either. */
interface Stale {
  endpoint: Endpoint | undefined;
  sessionId: string | undefined;
}

/**
 * A client of one daemon's REST API that finds its daemon with `refresh`
 * (which may start one) or `discover` (which must not), and registers a harness
 * session there: lazily on first use, and again whenever a request cannot
 * connect or is refused with 401 (the daemon restarted, on a new port or with a
 * new token) or with `unknown_session` (the session was ended under it), after
 * which the request is retried once. Tool requests may start a daemon; ending
 * the session only finds one. Every request carries `X-Clax-Session` once a
 * session is registered.
 *
 * With `remote` (spec 2026-10-08 §16), the client talks to the daemon of
 * another person's machine this home is connected to: every request is
 * signed with the machine's key, and a request naming the session carries
 * the secret its registration answered (§6.8), which the client keeps in
 * memory and in the session's credential file. A refused proof
 * (`invalid_session_proof`) is treated as `unknown_session`: the client
 * registers again.
 */
export class DaemonClient {
  private endpoint: Endpoint | undefined;
  private sessionId: string | undefined;
  /** A remote daemon's session's secret. */
  private sessionSecret: string | undefined;
  private registeredSession: Session | undefined;
  /** True when the session is registered with the daemon at `endpoint`. */
  private registered = false;
  /** The refresh in flight, so concurrent failures refresh once. */
  private refreshing: Promise<void> | undefined;

  /** `captureGit`, when given, captures the git state each registration
   * carries; it runs while the daemon is found. */
  constructor(
    private readonly refreshFn: Find,
    private readonly discoverFn: Find,
    private readonly registration: Registration,
    private readonly captureGit?: () => Promise<GitField>,
    private readonly remote?: Remote,
  ) {}

  /** Whether this client talks to a remote daemon. */
  isRemote(): boolean {
    return this.remote !== undefined;
  }

  /** The remote daemon this client talks to, if any. */
  remoteOf(): Remote | undefined {
    return this.remote;
  }

  /** The name of this session's credential file (its harness session ID's),
   * for a remote daemon only. */
  private credentialFile(): string | undefined {
    const id = this.registration.harness_session_id;
    return this.remote && id ? credentialFileName(this.registration.harness, id) : undefined;
  }

  private files(): SessionFiles | undefined {
    return this.remote ? SessionFiles.of(this.remote.home) : undefined;
  }

  /** The credentials a remote registration presents, in order (spec
   * 2026-10-08 §6.8): the session and secret held, then the one in the
   * session's credential file when it differs, then none. The local
   * daemon's: none. */
  private registrationCredentials(): (SessionCredential | undefined)[] {
    if (!this.remote) return [undefined];
    const out: (SessionCredential | undefined)[] = [];
    const held = this.sessionId && this.sessionSecret ? { session: this.sessionId, secret: this.sessionSecret } : undefined;
    if (held) out.push(held);
    const name = this.credentialFile();
    let filed: SessionCredential | undefined;
    try {
      filed = name ? this.files()!.read(name) : undefined;
    } catch { /* unreadable: registration makes a new one */ }
    if (filed && !(held && held.session === filed.session && held.secret === filed.secret)) out.push(filed);
    out.push(undefined);
    return out;
  }
  /** The browser base URL of the current daemon, once known. */
  browserBase(): string | undefined {
    return this.endpoint?.browserBase;
  }

  /** The session last registered, once registered. */
  session(): Session | undefined {
    return this.registeredSession;
  }

  /** Finds (or starts) the daemon and registers the session unless both are
   * done. With `budget`, the registration request is cancelled when it
   * aborts (finding the daemon is bounded by its own timeouts). */
  ensureSession(budget?: AbortSignal): Promise<void> {
    return this.ensure(this.refreshFn, undefined, budget);
  }

  private async ensure(find: Find, deadline?: number, budget?: AbortSignal): Promise<void> {
    if (this.endpoint && this.registered) return;
    await this.refresh(this.stale(), find, deadline, budget);
  }

  private stale(): Stale {
    return { endpoint: this.endpoint, sessionId: this.sessionId };
  }

  /** Re-discovers the daemon and registers the session there, unless another
   * caller already moved on from `stale` (the endpoint and session the failure
   * was seen with). Registering again after the session was ended inserts a
   * new live row with the same harness session ID. The registration request
   * is cut off at `deadline` (epoch ms), or when `budget` aborts. */
  private async refresh(stale: Stale, find: Find, deadline?: number, budget?: AbortSignal): Promise<void> {
    while (this.refreshing) await this.refreshing.catch(() => {});
    if (this.endpoint && this.registered && (this.endpoint !== stale.endpoint || this.sessionId !== stale.sessionId)) return;
    const call = currentCall();
    const run = (async () => {
      // The registration's git state, captured while the daemon is found.
      const git = this.captureGit?.().catch((): GitField => ({ capture: "unavailable" }));
      let endpoint: Endpoint;
      try {
        endpoint = await find();
      } catch (e) {
        throw new ClientError("unreachable", e instanceof Error ? e.message : String(e));
      }
      this.endpoint = endpoint;
      this.registered = false;
      const headers: Record<string, string> = { "content-type": "application/json", "x-clax-channel": "agent", "x-clax-via": VIA };
      if (!this.remote) headers.authorization = `Bearer ${endpoint.token}`;
      if (call?.encoded) headers["x-clax-call"] = call.encoded;
      if (git) headers["x-clax-git"] = encodeHeader(await git);
      // A remote daemon's live session is refreshed only with its secret:
      // the one held, else the one in its file, else none, which makes a new
      // session.
      const candidates = this.registrationCredentials();
      for (const [i, cred] of candidates.entries()) {
        const h = { ...headers };
        if (cred) {
          h["x-clax-session"] = cred.session;
          h[SESSION_SECRET_HEADER] = cred.secret;
        }
        let res: RawResponse;
        try {
          res = await attempt(endpoint.base, "/api/sessions", {
            method: "POST",
            headers: h,
            body: JSON.stringify(this.registration),
            timeoutMs: remaining(deadline, REQUEST_TIMEOUT_MS),
            signal: budget,
          }, this.remote);
        } catch (e) {
          // A credential the daemon refuses, or whose session it has no row
          // for (another or a reset daemon): the next one.
          if (e instanceof Failure && i < candidates.length - 1 && sessionRefused(e.error.status, e.error.error)) continue;
          throw e instanceof Failure ? e.error : e;
        }
        const answer = bodyJson(res);
        const session = sessionOf(answer);
        const issued = typeof answer.session_secret === "string" ? answer.session_secret : undefined;
        const secret = issued ?? (cred?.session === session.id ? cred.secret : undefined);
        const name = this.credentialFile();
        if (this.remote && secret && name) {
          // A registration whose file cannot be written still acts; the
          // agent's `clax` children then find no credential.
          try {
            this.files()!.write(name, session.harness_session_id, { session: session.id, secret });
          } catch { /* see above */ }
        }
        this.sessionId = session.id;
        this.sessionSecret = this.remote ? secret : undefined;
        this.registeredSession = session;
        this.registered = true;
        return;
      }
    })();
    this.refreshing = run;
    try {
      await run;
    } finally {
      this.refreshing = undefined;
    }
  }

  private headers(endpoint: Endpoint, extra: Record<string, string> = {}): Record<string, string> {
    // An agent channel (spec §16): every request says so.
    const h: Record<string, string> = { "x-clax-channel": "agent", "x-clax-via": VIA, ...extra };
    // A remote daemon's requests carry the grant, added as they are signed.
    if (!this.remote) h.authorization = `Bearer ${endpoint.token}`;
    if (this.sessionId) {
      h["x-clax-session"] = this.sessionId;
      if (this.remote && this.sessionSecret) h[SESSION_SECRET_HEADER] = this.sessionSecret;
    }
    return h;
  }

  /** The headers naming the call the current code runs for, if any: its
   * `x-clax-call`, and its `x-clax-git` (every request but a `GET` waits for
   * the capture; a `GET` carries it once it is there). */
  private async callHeaders(method: string): Promise<Record<string, string>> {
    const call = currentCall();
    const h: Record<string, string> = {};
    if (!call) return h;
    if (call.encoded) h["x-clax-call"] = call.encoded;
    const git = method === "GET" ? call.gitHeaderNow() : await call.gitHeader();
    if (git) h["x-clax-git"] = git;
    return h;
  }

  /** Sends a request after ensuring the session; on a refreshable failure,
   * refreshes and retries once. When the refresh fails, the original error is
   * thrown. With `keepSession`, a refusal of the session it names
   * ([`sessionRefused`]) is thrown as it is, never cured by registering a
   * new session. `opts.signal` bounds the ensuring too: once it aborts, the
   * request fails cancelled (`unreachable`). */
  private async request(path: Path, opts: RequestOptions, find: Find = this.refreshFn, deadline?: number, keepSession = false): Promise<RawResponse> {
    if (opts.signal) {
      const ensuring = this.ensure(find, deadline);
      // Left to finish on its own when cancelled: its failure is not this request's.
      ensuring.catch(() => {});
      await Promise.race([ensuring, abortOf(opts.signal)]);
      if (opts.signal.aborted) throw cancelled().error;
    } else await this.ensure(find, deadline);
    const endpoint = this.endpoint;
    if (!endpoint) throw new ClientError("unreachable", "no daemon found");
    const stale = this.stale();
    const call = await this.callHeaders(opts.method);
    const go = (ep: Endpoint) =>
      attempt(ep.base, typeof path === "function" ? path() : path, {
        ...opts,
        headers: this.headers(ep, { ...call, ...opts.headers }),
        timeoutMs: remaining(deadline, opts.timeoutMs ?? REQUEST_TIMEOUT_MS),
      }, this.remote);
    try {
      return await go(endpoint);
    } catch (e) {
      if (!(e instanceof Failure)) throw e;
      if (!e.refreshable) throw e.error;
      if (keepSession && sessionRefused(e.error.status, e.error.error)) throw e.error;
      try {
        await this.refresh(stale, find, deadline);
      } catch {
        throw e.error;
      }
      try {
        return await go(this.endpoint!);
      } catch (e2) {
        throw e2 instanceof Failure ? e2.error : e2;
      }
    }
  }

  private async json(path: Path, opts: RequestOptions, find?: Find, deadline?: number): Promise<any> {
    return bodyJson(await this.request(path, opts, find, deadline));
  }

  private jsonBody(method: string, body: unknown, timeoutMs = REQUEST_TIMEOUT_MS): RequestOptions {
    return { method, headers: { "content-type": "application/json" }, body: JSON.stringify(body), timeoutMs };
  }

  /** `POST /api/browser-login` (`{next}`): a one-use login code for a
   * browser to open, `{path, url, expires_in}`, `path` being
   * `/login?code=…&next=…` (the local daemon's alone). */
  browserLogin(next: string): Promise<any> {
    return this.json("/api/browser-login", this.jsonBody("POST", { next }));
  }

  /** `GET /healthz`: `{version, pid, started_at}`. */
  healthz(): Promise<any> {
    return this.json("/healthz", { method: "GET" });
  }

  /** `GET /api/artifacts`: `{artifacts: [..]}`, pinned first, then most recently updated. */
  list(): Promise<any> {
    return this.json("/api/artifacts", { method: "GET" });
  }

  /** `GET /api/artifacts?tag=…`: the artifacts carrying every tag in `tags`
   * (each an ID or a name), as `list` gives them. */
  listTagged(tags: string[]): Promise<any> {
    const q = new URLSearchParams(tags.map(t => ["tag", t])).toString();
    return this.json(`/api/artifacts?${q}`, { method: "GET" });
  }

  /** `GET /api/tags`: `{tags: [{id, name, colour, description, count, …}], colours, may_manage}`. */
  tags(): Promise<any> {
    return this.json("/api/tags", { method: "GET" });
  }

  /** `GET /api/inbox?…`: `{items, next_cursor, unread, total?}`. */
  inbox(query: URLSearchParams): Promise<any> {
    return this.json(`/api/inbox?${query}`, { method: "GET" });
  }

  /** `GET /api/inbox/summary`: `{unread, waiting, questions, latest}`. */
  inboxSummary(): Promise<any> {
    return this.json("/api/inbox/summary", { method: "GET" });
  }

  /** `GET /api/inbox/<id>`: `{item}`. */
  inboxItem(id: string): Promise<any> {
    return this.json(`/api/inbox/${encodeURIComponent(id)}`, { method: "GET" });
  }

  /** `POST /api/inbox/read` with `{ids}` or `{all, filter, upto}`:
   * `{marked, unread, undecided}`. */
  inboxMarkRead(body: Record<string, unknown>): Promise<any> {
    return this.json("/api/inbox/read", this.jsonBody("POST", body));
  }

  /** `POST /api/inbox/<id>/unread`: `{item, unread, undecided}`. */
  inboxMarkUnread(id: string): Promise<any> {
    return this.json(`/api/inbox/${encodeURIComponent(id)}/unread`, { method: "POST" });
  }

  /** `GET /api/artifacts/<id>/permissions`. */
  permissions(id: string): Promise<any> {
    return this.json(`/api/artifacts/${id}/permissions`, { method: "GET" });
  }

  /** `GET /api/me/usage?week=`, this week by default. */
  usage(week?: string): Promise<any> {
    const q = week === undefined ? "" : `?${new URLSearchParams({ week })}`;
    return this.json(`/api/me/usage${q}`, { method: "GET" });
  }

  /** `GET /api/queues`: `{queues}`, the queues the caller's person is a member of. */
  queues(): Promise<any> {
    return this.json("/api/queues", { method: "GET" });
  }

  /** `GET /api/queues/<qid>/reports?state=&cursor=`: `{reports, next}`. */
  queueReports(qid: string, state?: string, cursor?: string): Promise<any> {
    const q = new URLSearchParams();
    if (state !== undefined) q.set("state", state);
    if (cursor !== undefined) q.set("cursor", cursor);
    const qs = q.toString();
    return this.json(`/api/queues/${encodeURIComponent(qid)}/reports${qs ? `?${qs}` : ""}`, { method: "GET" });
  }

  /** `GET /api/queues/<qid>/reports/<tid>`: `{report}`. */
  queueReport(qid: string, tid: string): Promise<any> {
    return this.json(`/api/queues/${encodeURIComponent(qid)}/reports/${encodeURIComponent(tid)}`, { method: "GET" });
  }

  /** `GET /api/queues/<qid>/reports/<tid>/diagnostics?capture=<n>`: `{lines}`, capture `n`'s. */
  queueDiagnostics(qid: string, tid: string, capture: number): Promise<any> {
    return this.json(`/api/queues/${encodeURIComponent(qid)}/reports/${encodeURIComponent(tid)}/diagnostics?capture=${capture}`, { method: "GET" });
  }

  /** `POST /api/queues/<qid>/reports {title, body, url?, external_id?, metadata?}` as the session's person: `{report, url}`. */
  queueFile(qid: string, body: unknown): Promise<any> {
    return this.json(`/api/queues/${encodeURIComponent(qid)}/reports`, this.jsonBody("POST", body));
  }

  /** `POST /api/queues/<qid>/watch` (`on`) or `DELETE` (not `on`): the session watches the queue, or no longer does. */
  async queueWatch(qid: string, on: boolean): Promise<void> {
    await this.request(`/api/queues/${encodeURIComponent(qid)}/watch`, { method: on ? "POST" : "DELETE" });
  }

  /** The PNG the daemon serves at `path` (a queue report's `…/clip` or
   * `…/comments/<cid>/clip`): its `Content-Type` and bytes, at most `maxBytes`. */
  async pngAt(path: string, maxBytes: number): Promise<{ contentType: string | undefined; bytes: Buffer }> {
    const res = await this.request(path, { method: "GET", maxBytes });
    const ct = res.headers["content-type"];
    return { contentType: Array.isArray(ct) ? ct[0] : ct, bytes: res.body };
  }

  /** `POST /api/queues/<qid>/reports/<tid>/<action>` (`claim`, `renew`, `release`, `resolve`, `comments`, `fix`): the route's answer. */
  queueReportAction(qid: string, tid: string, action: string, body: unknown): Promise<any> {
    return this.json(`/api/queues/${encodeURIComponent(qid)}/reports/${encodeURIComponent(tid)}/${action}`, this.jsonBody("POST", body));
  }

  /** `PATCH /api/artifacts/<id>/tags` (`{add, remove}`): changes the tags it carries; `{artifact_id, tags, changed}`. */
  editTags(id: string, body: unknown): Promise<any> {
    return this.json(`/api/artifacts/${id}/tags`, this.jsonBody("PATCH", body));
  }

  /** `GET <api>` (`artifactPath` or `remoteArtifactPath`): `{artifact,
   * versions}`; this daemon's `artifact` carries `owner_session_id`,
   * `owner_live` and `owner_harness`. */
  get(api: string): Promise<any> {
    return this.json(api, { method: "GET" });
  }

  /** `POST /api/artifacts`: creates an artifact; `{artifact, version, url}`. */
  create(body: unknown): Promise<any> {
    return this.json("/api/artifacts", this.jsonBody("POST", body, PUBLISH_TIMEOUT_MS));
  }

  /** `POST /api/artifacts/<id>/versions`: publishes a new version; `{artifact, version, url}`. */
  publishVersion(id: string, body: unknown): Promise<any> {
    return this.json(`/api/artifacts/${id}/versions`, this.jsonBody("POST", body, PUBLISH_TIMEOUT_MS));
  }

  /** `PATCH /api/artifacts/<id>` with metadata fields; `{artifact}`. */
  patch(id: string, body: unknown): Promise<any> {
    return this.json(`/api/artifacts/${id}`, this.jsonBody("PATCH", body));
  }

  /** `POST /api/artifacts/<id>/fork`: forks a version (`{version?}`) into a new artifact; `{artifact, version, url}`. */
  fork(id: string, body: unknown): Promise<any> {
    return this.json(`/api/artifacts/${id}/fork`, this.jsonBody("POST", body, PUBLISH_TIMEOUT_MS));
  }

  /** `POST /api/artifacts/<id>/push`: publishes it to a public Clax
   * (`{remote?, mode?, question_id?}`); `{status: "pushed", url, …}`, or
   * `{status: "approval_pending", question_id, inbox_url}` while the owner
   * has not answered. */
  push(id: string, body: unknown): Promise<any> {
    return this.json(`/api/artifacts/${id}/push`, this.jsonBody("POST", body, PUBLISH_TIMEOUT_MS));
  }

  /** `DELETE /api/artifacts/<id>`: `{}` once deleted. A call the person has
   * to confirm first changes nothing and answers `{status:
   * "confirmation_pending", confirmation_id, confirm_url, decision,
   * expires_at}`; `confirmation` names their confirmation of it. */
  delete(id: string, confirmation?: string): Promise<any> {
    return this.json(`/api/artifacts/${id}`, confirmed({ method: "DELETE" }, confirmation));
  }

  /** Deletes a thread as the agent (`DELETE /api/artifacts/<id>/threads/<tid>`):
   * `{guidance}` on a thread not sent to the agent; pending and
   * `confirmation` as in `delete`. */
  deleteThread(id: string, tid: string, confirmation?: string): Promise<any> {
    return this.json(`/api/artifacts/${id}/threads/${encodeURIComponent(tid)}?as=agent`, confirmed({ method: "DELETE" }, confirmation));
  }

  /** `DELETE /api/tags/<tagId>`: `{deleted, artifacts}`; pending and
   * `confirmation` as in `delete`. */
  deleteTag(tagId: string, confirmation?: string): Promise<any> {
    return this.json(`/api/tags/${encodeURIComponent(tagId)}`, confirmed({ method: "DELETE" }, confirmation));
  }

  /** `PUT /api/artifacts/<id>/net-grants` `{hosts}`: `{declared, grants,
   * granted}`; pending and `confirmation` as in `delete`. */
  grantNet(id: string, hosts: string[], confirmation?: string): Promise<any> {
    return this.json(`/api/artifacts/${id}/net-grants`, confirmed(this.jsonBody("PUT", { hosts }), confirmation));
  }

  /** `PUT /api/artifacts/<id>/sample-grant`: `{granted, …}`; pending and
   * `confirmation` as in `delete`. */
  grantSample(id: string, confirmation?: string): Promise<any> {
    return this.json(`/api/artifacts/${id}/sample-grant`, confirmed({ method: "PUT" }, confirmation));
  }

  /** `PUT /api/artifacts/<id>/db-grants/<source>`: `{grant}`; pending and
   * `confirmation` as in `delete`. */
  grantRead(id: string, source: string, confirmation?: string): Promise<any> {
    return this.json(`/api/artifacts/${id}/db-grants/${encodeURIComponent(source)}`, confirmed({ method: "PUT" }, confirmation));
  }

  /** The stored bytes of `path` in version `n`, unwrapped
   * (`GET <api>/versions/<n>/files/<path>`). */
  async fileBytes(api: string, n: number, path: string): Promise<Buffer> {
    return (await this.request(`${api}/versions/${n}/files/${encodePath(path)}`, { method: "GET" })).body;
  }

  /** `POST /api/artifacts/<id>/assets` (multipart field `file`): `{asset, url}`.
   * Without `contentType` the part carries none and the daemon infers it from
   * `filename`. */
  uploadAsset(id: string, filename: string, contentType: string | undefined, bytes: Buffer): Promise<any> {
    if (contentType !== undefined && /[\r\n"]/.test(contentType)) {
      throw new ClientError("api", "invalid content type", 400, { code: "invalid_content_type", message: `invalid content type '${contentType}'` });
    }
    const boundary = `clax-${Math.random().toString(16).slice(2)}${Date.now().toString(16)}`;
    const name = filename.replace(/["\r\n\\]/g, "_");
    const body = Buffer.concat([
      Buffer.from(`--${boundary}\r\nContent-Disposition: form-data; name="file"; filename="${name}"\r\n${contentType === undefined ? "" : `Content-Type: ${contentType}\r\n`}\r\n`),
      bytes,
      Buffer.from(`\r\n--${boundary}--\r\n`),
    ]);
    return this.json(`/api/artifacts/${id}/assets`, {
      method: "POST",
      headers: { "content-type": `multipart/form-data; boundary=${boundary}` },
      body,
      timeoutMs: PUBLISH_TIMEOUT_MS,
    });
  }

  private docsPath(id: string, path: string, query: Record<string, string | undefined> = {}): string {
    const q = new URLSearchParams(Object.entries(query).filter((e): e is [string, string] => e[1] !== undefined));
    const qs = q.toString();
    return `/api/artifacts/${id}/docs/${encodePath(path)}${qs ? `?${qs}` : ""}`;
  }

  /** `GET /api/artifacts/<id>/docs/<path>`: `{doc}` (404 when absent or unreadable). */
  docGet(id: string, path: string, asLevel?: string): Promise<any> {
    return this.json(this.docsPath(id, path, { as_level: asLevel }), { method: "GET" });
  }

  /** `PUT /api/artifacts/<id>/docs/<path>` with `{data, if_version?}`: `{doc, created}`. */
  docPut(id: string, path: string, body: unknown, asLevel?: string): Promise<any> {
    return this.json(this.docsPath(id, path, { as_level: asLevel }), this.jsonBody("PUT", body));
  }

  /** `PATCH /api/artifacts/<id>/docs/<path>` with `{data, if_version?}`: `{doc}`. */
  docPatch(id: string, path: string, body: unknown, asLevel?: string): Promise<any> {
    return this.json(this.docsPath(id, path, { as_level: asLevel }), this.jsonBody("PATCH", body));
  }

  /** `DELETE /api/artifacts/<id>/docs/<path>?if_version=`: `{deleted}`. */
  docDelete(id: string, path: string, ifVersion?: number, asLevel?: string): Promise<any> {
    return this.json(this.docsPath(id, path, { if_version: ifVersion === undefined ? undefined : String(ifVersion), as_level: asLevel }), { method: "DELETE" });
  }

  /** `GET /api/artifacts/<id>/docs?<query>`: `{docs, next_cursor}`. */
  docList(id: string, query: [string, string][]): Promise<any> {
    return this.json(`/api/artifacts/${id}/docs?${new URLSearchParams(query)}`, { method: "GET" });
  }

  /** `POST /api/artifacts/<id>/docs:batch`: `{results}`. */
  docBatch(id: string, body: unknown, asLevel?: string): Promise<any> {
    const q = new URLSearchParams(asLevel === undefined ? {} : { as_level: asLevel }).toString();
    return this.json(`/api/artifacts/${id}/docs:batch${q ? `?${q}` : ""}`, this.jsonBody("POST", body));
  }

  /** `POST /api/artifacts/<id>/docs:str_replace`: `{doc}`. */
  docStrReplace(id: string, body: unknown, asLevel?: string): Promise<any> {
    const q = new URLSearchParams(asLevel === undefined ? {} : { as_level: asLevel }).toString();
    return this.json(`/api/artifacts/${id}/docs:str_replace${q ? `?${q}` : ""}`, this.jsonBody("POST", body));
  }

  /** `GET <api>/threads`: `{threads, next_cursor}`. */
  threads(api: string, includeResolved: boolean, cursor?: string): Promise<any> {
    const q = new URLSearchParams({ include_resolved: String(includeResolved) });
    if (cursor !== undefined) q.set("cursor", cursor);
    return this.json(`${api}/threads?${q}`, { method: "GET" });
  }

  /** `GET <api>/threads/<tid>`: `{thread}`. */
  thread(api: string, tid: string): Promise<any> {
    return this.json(`${api}/threads/${encodeURIComponent(tid)}`, { method: "GET" });
  }

  /**
   * An agent reply: `{comment, thread}` (with `addressed: "pending"` when `addressed` marked a live page's
   * thread), or `{guidance}` on a thread not sent to the agent. `addressed` is sent only when true. Under
   * idempotency key `key` (a remote artifact's reply), the request sent again is answered with the comment
   * the first made.
   */
  reply(api: string, tid: string, text: string, addressed = false, key?: string): Promise<any> {
    const body: Record<string, unknown> = { body: text, author_kind: "agent" };
    if (addressed) body.addressed = true;
    return this.json(`${api}/threads/${encodeURIComponent(tid)}/comments`, idempotent(this.jsonBody("POST", body), key));
  }

  /** Resolves a thread as the agent: `{thread}`, or `{guidance}` on a thread not sent to the agent; under
   * idempotency key `key`, as `reply`. */
  resolve(api: string, tid: string, key?: string): Promise<any> {
    return this.json(`${api}/threads/${encodeURIComponent(tid)}/resolve`, idempotent(this.jsonBody("POST", { as: "agent" }), key));
  }

  /** Reopens a thread as the agent: `{thread}`, or `{guidance}` on a thread not sent to the agent; under
   * idempotency key `key`, as `reply`. */
  reopen(api: string, tid: string, key?: string): Promise<any> {
    return this.json(`${api}/threads/${encodeURIComponent(tid)}/reopen`, idempotent(this.jsonBody("POST", { as: "agent" }), key));
  }

  /** `POST <api>/threads` (multipart): opens a thread on version `version` at
   * `anchor`, its first comment `text` the agent's: `{thread}`. */
  createThread(api: string, version: number, anchor: unknown, text: string): Promise<any> {
    const boundary = `clax-${randomUUID()}`;
    const fields: [string, string][] = [["author_kind", "agent"], ["version", String(version)], ["anchor", JSON.stringify(anchor)], ["body", text]];
    const parts = fields.map(([name, value]) => `--${boundary}\r\nContent-Disposition: form-data; name="${name}"\r\n\r\n${value}\r\n`);
    return this.json(`${api}/threads`, {
      method: "POST",
      headers: { "content-type": `multipart/form-data; boundary=${boundary}` },
      body: `${parts.join("")}--${boundary}--\r\n`,
    });
  }

  /** `PUT /api/sessions/<sid>/watches/<id>`: `{watch}`. */
  watch(id: string, replies: boolean): Promise<any> {
    return this.json(() => `${this.sessionPath()}/watches/${id}`, this.jsonBody("PUT", { replies_armed: replies }));
  }

  /** `DELETE /api/sessions/<sid>/watches/<id>`. */
  async unwatch(id: string): Promise<void> {
    await this.request(() => `${this.sessionPath()}/watches/${id}`, { method: "DELETE" });
  }

  /** `PUT /api/sessions/<sid>/remote-watches`: watches artifact `raid` of
   * connected remote `rid` (at `url` there); `{watch, mirror, artifact_id, url, remote}`. */
  remoteWatch(rid: string, raid: string, url: string, replies: boolean): Promise<any> {
    return this.json(() => `${this.sessionPath()}/remote-watches`, this.jsonBody("PUT", { remote: rid, artifact_id: raid, url, replies_armed: replies }));
  }

  /** `DELETE /api/sessions/<sid>/remote-watches`: stops watching artifact `raid` of remote `rid`. */
  async remoteUnwatch(rid: string, raid: string, url: string): Promise<void> {
    await this.request(() => `${this.sessionPath()}/remote-watches`, this.jsonBody("DELETE", { remote: rid, artifact_id: raid, url }));
  }

  /** `PUT /api/sessions/<sid>/live-watches`: a scope watch on the page `url`; `{live_watch, page, site, covered}`. */
  liveWatch(url: string, replies: boolean): Promise<any> {
    return this.json(() => `${this.sessionPath()}/live-watches`, this.jsonBody("PUT", { url, replies_armed: replies }));
  }

  /** `DELETE /api/sessions/<sid>/live-watches?url=`: `{page_url, removed}`. */
  liveUnwatch(url: string): Promise<any> {
    return this.json(() => `${this.sessionPath()}/live-watches?${new URLSearchParams({ url })}`, { method: "DELETE" });
  }

  /** `GET /api/live/pages?url=`: `{page, route}`, `page` null when the URL has no live page. */
  livePage(url: string): Promise<any> {
    return this.json(`/api/live/pages?${new URLSearchParams({ url })}`, { method: "GET" });
  }

  /** `GET /api/resolve?url=`: what the URL names, `{kind, …}` (`resolved`
   * in `clax.ts` reads it). */
  resolveUrl(url: string): Promise<any> {
    return this.json(`/api/resolve?${new URLSearchParams({ url })}`, { method: "GET" });
  }

  /** Hands thread `tid` of the remote artifact at `api` (`remoteArtifactPath`) to the agent `to` names
   * there, or releases it: `{thread}`. This daemon's own threads are handed off through the session
   * (`handoff`). */
  remoteHandoff(api: string, tid: string, to?: string): Promise<any> {
    return this.json(`${api}/threads/${encodeURIComponent(tid)}/handoff`, this.jsonBody("POST", to === undefined ? {} : { to }));
  }

  /** `PUT /api/sessions/<sid>/working/<id>`: `{working, message_truncated}`. */
  setWorking(id: string, body: { thread_ids?: string[]; message?: string; background?: boolean }): Promise<any> {
    return this.json(() => `${this.sessionPath()}/working/${id}`, this.jsonBody("PUT", body));
  }

  /** `DELETE /api/sessions/<sid>/working/<id>`: `{cleared, working}`. */
  clearWorking(id: string, threadIds?: string[]): Promise<any> {
    const q = threadIds ? `?${new URLSearchParams({ thread_ids: threadIds.join(",") })}` : "";
    return this.json(() => `${this.sessionPath()}/working/${id}${q}`, { method: "DELETE" });
  }

  /** `PUT /api/sessions/<sid>/drafts/<id>`: `{draft, note_truncated}`. */
  putDraft(id: string, body: Record<string, unknown>): Promise<any> {
    return this.json(() => `${this.sessionPath()}/drafts/${id}`, this.jsonBody("PUT", body));
  }

  /** `POST /api/sessions/<sid>/git-token/<id>` `{scope}`: `{remote, token, expires_at, clone_command, jj_clone_command, existing_checkout, …}`. */
  gitToken(id: string, scope: "read" | "write"): Promise<any> {
    return this.json(() => `${this.sessionPath()}/git-token/${id}`, this.jsonBody("POST", { scope }));
  }

  /** `DELETE /api/sessions/<sid>/drafts/<id>`: `{ended}`. */
  deleteDraft(id: string): Promise<any> {
    return this.json(() => `${this.sessionPath()}/drafts/${id}`, { method: "DELETE" });
  }

  /** `POST /api/sessions/<sid>/working/renew`: `{renewed}`. Never starts a daemon. */
  renewWorking(): Promise<any> {
    return this.json(() => `${this.sessionPath()}/working/renew`, this.jsonBody("POST", {}), this.discoverFn);
  }

  /** `POST /api/sessions/<sid>/working/end`: `{cleared}`. `backgroundWork` is
   * whether work is still running in the background, when known. Never starts
   * a daemon. */
  endWorking(backgroundWork?: boolean): Promise<any> {
    const body = backgroundWork === undefined ? {} : { background_work: backgroundWork };
    return this.json(() => `${this.sessionPath()}/working/end`, this.jsonBody("POST", body), this.discoverFn);
  }

  /** `GET /api/sessions/<sid>/watches`: `{watches}`. */
  watches(): Promise<any> {
    return this.json(() => `${this.sessionPath()}/watches`, { method: "GET" });
  }

  /** `GET /api/sessions/<sid>`: `{session, push, person, rights}`. */
  sessionInfo(): Promise<any> {
    return this.json(this.sessionPath, { method: "GET" });
  }

  /** `PATCH /api/sessions/<sid>` `{name}`: the agent names itself (spec
   * §11); `{session}`. */
  setName(name: string): Promise<any> {
    return this.json(this.sessionPath, this.jsonBody("PATCH", { name }));
  }

  /** `POST /api/sessions/<sid>/approvals` `{artifact_id?, thread_id?,
   * author?}` (spec §9.2): `{approval_id, status, scope, request, requests}`. */
  approvalAsk(body: { artifact_id?: string; thread_id?: string; author?: string }): Promise<any> {
    return this.json(() => `${this.sessionPath()}/approvals`, this.jsonBody("POST", body));
  }

  /** `GET /api/sessions/<sid>/approvals/<rid>?wait=<waitS>`: `{approval_id,
   * status, scope, request, waited_s}`. The deadline is `waitS` plus 10 s.
   * `rid` must be a ULID. */
  approvalWait(rid: string, waitS: number): Promise<any> {
    const q = new URLSearchParams({ wait: String(waitS) });
    return this.json(() => `${this.sessionPath()}/approvals/${rid}?${q}`, { method: "GET", timeoutMs: (waitS + 10) * 1000 });
  }

  /** `POST /api/sessions/<sid>/threads/<tid>/handoff` `{to?}` (spec §12):
   * `{thread}`. `tid` must be a ULID. */
  handoff(tid: string, to?: string): Promise<any> {
    return this.json(() => `${this.sessionPath()}/threads/${tid}/handoff`, this.jsonBody("POST", to === undefined ? {} : { to }));
  }

  /** Thread `tid`'s clip on artifact `aid`
   * (`GET /api/artifacts/<aid>/threads/<tid>/clip`): its `Content-Type` and
   * bytes, at most `maxBytes` of them; `signal` cancels it. */
  async clipBytes(aid: string, tid: string, maxBytes: number, signal?: AbortSignal): Promise<{ contentType: string | undefined; bytes: Buffer }> {
    const res = await this.request(`/api/artifacts/${aid}/threads/${tid}/clip`, { method: "GET", maxBytes, signal });
    const ct = res.headers["content-type"];
    return { contentType: Array.isArray(ct) ? ct[0] : ct, bytes: res.body };
  }

  /** `POST /api/sessions/<sid>/questions` with `source: "ask"`: `{question,
   * mode, terminal_after_s, surface_open, where_to_ask}`; `threadId` is a
   * thread of `artifactId`, and `inTerminal` records an in-terminal
   * question, which Clax shows but does not ask. */
  askCreate(questions: unknown[], artifactId?: string, threadId?: string, inTerminal = false): Promise<any> {
    return this.json(() => `${this.sessionPath()}/questions`, this.jsonBody("POST", { source: "ask", questions, artifact_id: artifactId ?? null, thread_id: threadId ?? null, in_terminal: inTerminal }));
  }

  /** `GET /api/sessions/<sid>/questions/<qid>?wait=<waitS>`: `{question,
   * waited_s}`. The deadline is `waitS` plus 10 s. `qid` must be a ULID. */
  askWait(qid: string, waitS: number): Promise<any> {
    const q = new URLSearchParams({ wait: String(waitS) });
    return this.json(() => `${this.sessionPath()}/questions/${qid}?${q}`, { method: "GET", timeoutMs: (waitS + 10) * 1000 });
  }

  /** `POST /api/sessions/<sid>/questions/<qid>/withdraw`: `{question}`; 409
   * `question_closed` when it is not open. `qid` must be a ULID. */
  askWithdraw(qid: string): Promise<any> {
    return this.json(() => `${this.sessionPath()}/questions/${qid}/withdraw`, this.jsonBody("POST", {}));
  }

  /** `GET /api/sessions/<sid>/where-to-ask`: `{where_to_ask, signals}`. */
  whereToAsk(): Promise<any> {
    return this.json(() => `${this.sessionPath()}/where-to-ask`, { method: "GET" });
  }

  /** `POST /api/remotes/requests {url, reason?}` as this session: asks the
   * person to connect the Clax instance `url` is on (spec
   * 2026-10-29-remote-instances §3): `{status, request?, remote?, until?}`. */
  remoteRequest(url: string, reason?: string): Promise<any> {
    return this.json(() => "/api/remotes/requests", this.jsonBody("POST", reason === undefined ? { url } : { url, reason }));
  }

  /** `GET /api/remotes/requests/<id>?wait=<waitS>`: `{request_id, status,
   * origin, name, remote?, waited_s, call_again}`. `id` must be a ULID. */
  remoteRequestWait(id: string, waitS: number): Promise<any> {
    const q = new URLSearchParams({ wait: String(waitS) });
    return this.json(() => `/api/remotes/requests/${id}?${q}`, { method: "GET", timeoutMs: (waitS + 10) * 1000 });
  }

  /** `POST /api/queue-requests {name, origins, reporters_see?, note?}` as
   * this session: `{request}`, waiting for the session's person. */
  queueRequest(body: unknown): Promise<any> {
    return this.json(() => "/api/queue-requests", this.jsonBody("POST", body));
  }

  /** `GET /api/queue-requests/<id>?wait=<waitS>`: `{request}` (and
   * `grant_taken` once its grant was taken), changing nothing. The
   * deadline is `waitS` plus 10 s. `id` must be a ULID. */
  queueRequestWait(id: string, waitS: number): Promise<any> {
    const q = new URLSearchParams({ wait: String(waitS) });
    return this.json(() => `/api/queue-requests/${id}?${q}`, { method: "GET", timeoutMs: (waitS + 10) * 1000 });
  }

  /** `POST /api/queue-requests/<id>/take`: the answer to a request no
   * longer pending, with the queue's service grant (`grant`, `token`,
   * `private_key`) on the first take of an approved one, or `grant_taken`
   * on a later one. `id` must be a ULID. */
  queueRequestTake(id: string): Promise<any> {
    return this.json(() => `/api/queue-requests/${id}/take`, this.jsonBody("POST", {}));
  }

  /** `POST /api/sessions/<sid>/terminal`: the person typed a prompt (spec
   * 2026-10-16-ask-where-attention-is-design §1). Only discovers a running
   * daemon, never starts one. */
  noteTerminal(): Promise<any> {
    return this.json(() => `${this.sessionPath()}/terminal`, this.jsonBody("POST", {}), this.discoverFn);
  }

  /** `GET /api/sessions/<sid>/feedback` for `tier`, waiting up to `waitS`
   * seconds (`artifact` narrows it to one artifact): `{feedback, text,
   * waited_s}`. The deadline is `waitS` plus 10 s; `signal` cancels it. */
  feedback(tier: string, waitS: number, artifact?: string, signal?: AbortSignal): Promise<any> {
    const q = new URLSearchParams({ tier, wait: String(waitS) });
    if (artifact !== undefined) q.set("artifact", artifact);
    return this.json(() => `${this.sessionPath()}/feedback?${q}`, { method: "GET", timeoutMs: (waitS + 10) * 1000, signal });
  }

  /** [`feedback`] for a background poll: it only discovers a running daemon
   * (registering the session there again when needed) and never starts one,
   * so a daemon the person stopped stays stopped. */
  pollFeedback(tier: string, waitS: number, signal: AbortSignal): Promise<any> {
    const q = new URLSearchParams({ tier, wait: String(waitS) });
    return this.json(() => `${this.sessionPath()}/feedback?${q}`, { method: "GET", timeoutMs: (waitS + 10) * 1000, signal }, this.discoverFn);
  }

  /** `POST /api/sessions/<sid>/feedback/ack` `{thread_ids}`: acknowledges every
   * row of the session on these threads, in requests of at most
   * `MAX_ACK_IDS` IDs; `{acknowledged}`, summed over the requests. */
  ack(threadIds: string[]): Promise<{ acknowledged: number }> {
    return this.ackBy("thread_ids", threadIds);
  }

  /** `POST /api/sessions/<sid>/feedback/ack` `{comment_ids}`: acknowledges the
   * session's rows for these comments only, in requests of at most
   * `MAX_ACK_IDS` IDs; `{acknowledged}`, summed over the requests. */
  ackComments(commentIds: string[]): Promise<{ acknowledged: number }> {
    return this.ackBy("comment_ids", commentIds);
  }

  private async ackBy(key: "thread_ids" | "comment_ids", ids: string[]): Promise<{ acknowledged: number }> {
    let acknowledged = 0;
    for (let i = 0; i < ids.length; i += MAX_ACK_IDS) {
      const r = await this.json(() => `${this.sessionPath()}/feedback/ack`, this.jsonBody("POST", { [key]: ids.slice(i, i + MAX_ACK_IDS) }));
      if (typeof r?.acknowledged === "number") acknowledged += r.acknowledged;
    }
    return { acknowledged };
  }

  /** `POST /api/sessions/<sid>/tool-calls`: reports a finished tool call
   * (spec §6.7), within [`REPORT_TIMEOUT_MS`]. Never starts a daemon or
   * registers a session: without a registered session there is nothing to
   * report to, and it resolves at once. */
  async reportToolCall(report: ToolCallReport): Promise<void> {
    if (!this.registeredSession) return;
    await this.json(() => `${this.sessionPath()}/tool-calls`, this.jsonBody("POST", report, REPORT_TIMEOUT_MS), this.discoverFn, Date.now() + REPORT_TIMEOUT_MS);
    // A working session's credential file is in use.
    const name = this.credentialFile();
    if (name && this.sessionId) this.files()!.touch(name, this.sessionId);
  }

  /** `PATCH /api/sessions/<id>` `{"ended": true}` for the registered session,
   * within `timeoutMs` (default [`END_TIMEOUT_MS`]) for the requests.
   * Never starts a daemon. `undefined` when no session was registered, or
   * when the daemon says the session already ended (`unknown_session`, or a
   * remote daemon's `invalid_session_proof`): no session is registered just
   * to end it. */
  async endSession(timeoutMs = END_TIMEOUT_MS): Promise<Session | undefined> {
    if (!this.registeredSession) return undefined;
    try {
      const res = await this.request(this.sessionPath, this.sessionPatch({ ended: true }), this.discoverFn, Date.now() + timeoutMs, true);
      return sessionOf(bodyJson(res));
    } catch (e) {
      if (e instanceof ClientError && sessionRefused(e.status, e.error)) return undefined;
      throw e;
    } finally {
      // A remote session's credential goes with it (spec 2026-10-08 §6.8).
      const name = this.credentialFile();
      if (name && this.sessionId) this.files()!.remove(name, this.sessionId);
    }
  }

  private sessionPatch(body: unknown): RequestOptions {
    return this.jsonBody("PATCH", body);
  }

  /** The path of this client's session (`/api/sessions/<id>`), as of the attempt. */
  private readonly sessionPath = () => `/api/sessions/${this.sessionId ?? ""}`;
}

/** The daemon's route of its own artifact `id`, under which its artifact
 * routes are. A connected remote's artifact has the same routes under
 * `remoteArtifactPath`; the methods that take an `api` take either. */
export function artifactPath(id: string): string {
  return `/api/artifacts/${id}`;
}

/** The daemon's route of artifact `raid` on connected remote `rid`. */
export function remoteArtifactPath(rid: string, raid: string): string {
  return `/api/remotes/${encodeURIComponent(rid)}/artifacts/${encodeURIComponent(raid)}`;
}

/** `opts` naming the person's confirmation `id` of what it does, when there
 * is one. */
function confirmed(opts: RequestOptions, id: string | undefined): RequestOptions {
  if (id !== undefined) opts.headers = { ...opts.headers, "x-clax-confirmation": id };
  return opts;
}

/** `opts` with an `Idempotency-Key` of `key`, when there is one. */
function idempotent<T extends { headers?: Record<string, string> }>(opts: T, key: string | undefined): T {
  if (key !== undefined) opts.headers = { ...opts.headers, "idempotency-key": key };
  return opts;
}
