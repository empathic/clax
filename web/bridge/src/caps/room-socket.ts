// The `room` capability's connection on the page's own origin: one WebSocket
// per document to the site's `/_clax/api/room?peer=<label>` (the daemon's
// frames and levels are in docs/contract.md "Room protocol"), as whoever the
// site's cookie names, framed or top-level. Its frames reach room.ts as the
// pushes of ns "room" (`welcome`, `peers`, `peer`, `left`, `msg`,
// `connection`, `error`). The label is kept across reconnects; on reconnect
// the page's latest presence is sent again and its rooms joined again.
//
// The site fixes a socket's level when it opens, so when the viewer changes
// (a guest who names themselves moves to a higher level) the room opens a
// new socket under the same label, which replaces the old one without the
// page seeing it leave; the page's emits and joins meanwhile wait for the
// new socket rather than being dropped. It learns of the change from a framing Clax shell
// (`room/viewer`, after `room.watch`), and, top-level, from the site's
// `whoami` read again as the page comes back into view.
//
// Closed 4401 `reproof` (its site pass too old to go on without being proved
// again), the room connects once more with the pass the browser holds then;
// framed, if the site refuses that one too, once more after the shell's next
// hand-off lands (`room/pass`: the shell made the frame's pass again in the
// background). A socket that closes before it opens says nothing of why, so
// the site's `whoami` tells a refusal (401) from a network error or an
// unrelated failure, after which it goes on reconnecting; only a refusal
// past those tries ends the room `revoked` (rule 10 of the access design of
// 2026-12-17).
//
// The shell's hand-off reaches an open socket too: the room presents the
// frame's new pass to it (`POST /_clax/api/room/pass`, the cookie carrying
// it), which lives by it from then on (rule 12) instead of closing 4401
// `reproof` at the hour or the hard limit of the pass it connected with.
//
// Framed, the socket waits for the shell's answer to `watch`: a shell whose
// view has no rooms (the Clax app's, whose scheme handlers carry no
// WebSocket) refuses it `capability_disabled`, and then no socket opens and
// every room call is refused so.
import { CapabilityError, isCapabilityError, type Rpc } from "../rpc";
import type { OriginClient } from "./origin-client";

/** Delays between reconnect attempts; the last repeats. */
export const RECONNECT_MS = [1000, 2000, 5000];
export const ACK_TIMEOUT_MS = 10_000;

const ALPHABET = "0123456789abcdefghijklmnopqrstuv";

/** Sixteen random characters of [0-9a-v]: one open document's peer label. */
export function peerLabel(): string {
  return [...crypto.getRandomValues(new Uint8Array(16))].map(b => ALPHABET[b & 31]).join("");
}

type Frame = { t: string; id?: number; code?: string; message?: string; dropped?: boolean; [k: string]: unknown };
type Waiter = { resolve(f: Frame): void; reject(e: unknown): void; timer: ReturnType<typeof setTimeout> };
type Shell = Pick<Rpc, "use" | "call" | "on">;
type Who = { kind?: unknown; id?: unknown; level?: unknown } | null;

/** Who `w` is, as far as the room's level goes. */
const whoKey = (w: Who) => (w ? `${String(w.kind)}|${String(w.id ?? "")}|${String(w.level)}` : "");

/** The room's connection for room.ts's `roomNamespace`; `shell` is the
 * framing shell's connection (false top-level). */
export function originRoom(client: Pick<OriginClient, "socket" | "call">, shell: Shell | false): Pick<Rpc, "call" | "on"> {
  let label = peerLabel();
  const listeners = new Map<string, Set<(d: unknown) => void>>();
  const push = (topic: string, data: unknown) => { for (const fn of [...(listeners.get(topic) ?? [])]) fn(data); };
  let ws: WebSocket | null = null;
  let isOpen = false;
  let wanted = false;
  let terminal = false;
  let attempt = 0;
  // Since the server closed the socket 4401 `reproof` (its site pass too
  // old to renew without a ticket), and until one opens: "now" while the
  // next socket carries the pass the browser holds now; "handoff" once
  // that was refused and a framed page waits for its shell's next hand-off
  // (or connects with the pass it brought).
  let reproofing: "now" | "handoff" | null = null;
  // Framed, waiting for the shell's next hand-off to connect once more.
  let awaitingHandoff = false;
  let seq = 0;
  const presence = new Map<string | null, unknown>();
  const joined = new Set<string>();
  const waiting = new Map<number, Waiter>();
  // The socket a viewer change replaced: closed once its successor opens.
  let retired: WebSocket | null = null;
  // Who the site said the viewer was when the socket last opened.
  let who: string | null = null;
  // While a viewer change's socket opens, the page still sees the room
  // connected: its emits and joins wait for that socket, which settles this.
  let reopening: Promise<void> | null = null;
  let reopened = () => {};

  const send = (m: unknown) => { if (ws && isOpen) ws.send(JSON.stringify(m)); };
  const whoami = () => client.call("user", "whoami", []).then(w => whoKey(w as Who), () => null);

  function failWaiters(message: string) {
    for (const w of waiting.values()) { clearTimeout(w.timer); w.reject(new CapabilityError("upstream_error", message, {}, "room")); }
    waiting.clear();
  }

  function request(msg: Record<string, unknown>): Promise<Frame> {
    if (!ws || !isOpen) return Promise.reject(new CapabilityError("upstream_error", "the room is not connected", {}, "room"));
    const id = ++seq;
    const s = ws;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => { waiting.delete(id); reject(new CapabilityError("upstream_error", "the room did not answer within 10 s", {}, "room")); }, ACK_TIMEOUT_MS);
      waiting.set(id, { resolve, reject, timer });
      s.send(JSON.stringify({ ...msg, id }));
    });
  }

  function rejoin(room: string) {
    request({ t: "join", room }).catch(e => {
      joined.delete(room);
      push("error", { room, code: e instanceof CapabilityError ? e.code : "upstream_error", message: e instanceof Error ? e.message : String(e) });
    });
  }

  function onFrame(f: Frame) {
    if (f.t === "ack" || f.t === "nack") {
      const w = waiting.get(f.id as number);
      if (!w) return;
      waiting.delete(f.id as number);
      clearTimeout(w.timer);
      // A spectator's emit (spec 2026-10-11-clax-dev-hosted-design §16.1)
      // is the contract's transient `upstream_error`.
      if (f.t === "ack") w.resolve(f);
      else w.reject(new CapabilityError(f.code === "spectator" ? "upstream_error" : String(f.code), String(f.message), {}, "room"));
      return;
    }
    const { t, ...data } = f;
    if (["welcome", "peers", "peer", "left", "msg"].includes(t)) push(t, data);
  }

  function connect() {
    if (!wanted || terminal || ws) return;
    let s: WebSocket;
    try {
      s = client.socket(`room?peer=${label}`);
    } catch {
      terminal = true;
      reopened();
      push("error", { room: null, code: "not_granted", message: "this view cannot join the room" });
      return;
    }
    ws = s;
    // Top-level, who the viewer is now, to notice a change later.
    if (!shell) void whoami().then(k => { if (ws === s && k !== null) who = k; });
    s.onopen = () => {
      if (ws !== s) return;
      retired?.close(1000, "renamed");
      retired = null;
      isOpen = true;
      attempt = 0;
      reproofing = null;
      push("connection", { connected: true });
      for (const [room, state] of presence) send({ t: "presence", room, state });
      for (const room of joined) rejoin(room);
      reopened();
    };
    s.onmessage = e => {
      if (ws !== s || typeof e.data !== "string") return;
      let f: unknown;
      try { f = JSON.parse(e.data); } catch { return; }
      if (f && typeof f === "object" && typeof (f as Frame).t === "string") onFrame(f as Frame);
    };
    s.onclose = e => {
      if (ws !== s) return;
      ws = null;
      const was = isOpen;
      isOpen = false;
      failWaiters("the room connection closed");
      reopened();
      if (was) push("connection", { connected: false });
      // Another viewer's socket holds the label: take a fresh one.
      if (e.code === 4403 && e.reason === "peer_taken") label = peerLabel();
      else if (e.code === 4401 && e.reason === "reproof") reproofing = "now";
      else if (reproofing && !was) {
        void refusedOrNot();
        return;
      } else if (e.code === 4403 || e.code === 4409) {
        terminal = true;
        if (e.code === 4403) {
          const code = e.reason === "revoked" ? "revoked" : "not_granted";
          push("error", { room: null, code, message: code === "revoked" ? "this view's access to the room was withdrawn" : "this view cannot join the room" });
        }
        return;
      }
      retry();
    };
  }

  const retry = () => { setTimeout(connect, RECONNECT_MS[Math.min(attempt++, RECONNECT_MS.length - 1)]); };

  /** A socket closed before it opened while reproofing: the site's
   * `whoami` says whether the pass the browser holds is refused. Refused,
   * a framed page waits for its shell's next hand-off once, and otherwise
   * the room ends; served, or the site not reached, it connects again. */
  async function refusedOrNot() {
    const refused = await client.call("user", "whoami", []).then(
      () => false,
      e => isCapabilityError(e) && e.code === "unauthenticated",
    );
    if (!wanted || terminal || ws) return;
    if (!refused) return retry();
    if (shell && reproofing === "now") {
      reproofing = "handoff";
      awaitingHandoff = true;
      return;
    }
    terminal = true;
    push("error", { room: null, code: "revoked", message: "this view's access to the room was withdrawn" });
  }

  /** The shell made the frame's pass again: an open socket takes it (a
   * refusal changes nothing), and a room waiting for it connects once
   * more. One connecting carries it already. */
  function handedOff() {
    if (ws && isOpen) client.call("room", "pass", []).catch(() => {});
    if (!awaitingHandoff) return;
    awaitingHandoff = false;
    connect();
  }

  /** The viewer changed: a new socket under the same label, at their new
   * level, replaces the old one once it opens; the page sees no leave. */
  function renamed() {
    if (!wanted || terminal || !ws) return;
    const old = ws;
    old.onopen = old.onmessage = old.onclose = null;
    retired?.close(1000, "renamed");
    retired = old;
    ws = null;
    isOpen = false;
    failWaiters("the room reconnected");
    reopening ??= new Promise(resolve => { reopened = () => { reopening = null; reopened = () => {}; resolve(); }; });
    connect();
  }

  // The shell's refusal of rooms for this view, once it answered `watch`.
  let disabled: CapabilityError | null = null;
  // Whether that answer came (always, top-level): until it does, calls wait.
  let settled = !shell;
  const watched: Promise<unknown> = shell
    ? shell.use("room").then(g => {
      if (!g) return;
      shell.on("room", "viewer", renamed);
      shell.on("room", "pass", handedOff);
      return shell.call("room", "watch", []);
    }).catch(e => { if (isCapabilityError(e) && e.code === "capability_disabled") disabled = e; })
      .finally(() => { settled = true; })
    : Promise.resolve();
  document.addEventListener("visibilitychange", () => {
    if (shell || document.visibilityState !== "visible" || who === null) return;
    void whoami().then(k => {
      if (k === null || k === who) return;
      who = k;
      renamed();
    });
  });
  // A page leaving for good (not kept whole in the back/forward cache) closes its socket.
  addEventListener("pagehide", e => {
    if (e.persisted) return;
    wanted = false;
    ws?.close(1000, "left");
  });

  return {
    async call(_ns, method, args) {
      if (!settled) await watched;
      if (disabled && method !== "leave") throw disabled;
      switch (method) {
        case "connect":
          wanted = true;
          connect();
          return null;
        case "presence": {
          const room = (args[0] ?? null) as string | null;
          presence.set(room, args[1]);
          send({ t: "presence", room, state: args[1] });
          return null;
        }
        case "emit": {
          if (reopening) await reopening;
          if (!ws || !isOpen) return { dropped: false };
          const msg: Record<string, unknown> = { t: "emit", room: args[0] ?? null, topic: args[1] };
          if (args.length > 2) msg.data = args[2];
          const f = await request(msg);
          return { dropped: f.dropped === true };
        }
        case "join": {
          const room = String(args[0]);
          if (reopening) await reopening;
          await request({ t: "join", room });
          joined.add(room);
          return null;
        }
        case "leave": {
          const room = String(args[0]);
          joined.delete(room);
          presence.delete(room);
          send({ t: "leave", room });
          return null;
        }
        default:
          throw new CapabilityError("capability_removed", `room.${method} is not part of this runtime`);
      }
    },
    on(_ns, topic, fn) {
      let set = listeners.get(topic);
      if (!set) listeners.set(topic, (set = new Set()));
      set.add(fn);
      return () => { set!.delete(fn); };
    },
  };
}
