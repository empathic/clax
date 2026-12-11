// The main module of the dynamic Worker a clax's library service runs in
// (src/sandbox/mod.rs, LoaderService). The sandbox writes before it the line
// `const PACKS = {...};`, each pack's `clax` operations and token, as
// clax_bot_sandbox::SERVICE takes them; the service's JavaScript is the
// module clax-service.js, and each pack's library the ES module
// packs/<pack>/lib.js, imported the first time one of its operations is
// invoked.
//
// The Worker's instance calls `invoke(job, host)` once for each invocation,
// one request each, while it holds the service: `job` is the JSON of {pack,
// op, args, nowMs, seed, ops, maxCalls, maxCallArgsBytes, maxLogBytes,
// truncated}, `host` a function back into the instance for that invocation.
// An invocation made from inside a host call of another is a request of its
// own, served while the other waits. Messages are a script run's
// (driver.js): {records, logs, call} for each host call, answered {ok,
// json} or {stop}, and {final: {records, logs, done?, stop?, never?,
// gone?}} at the end. An invocation that goes over its host calls, or whose
// host answers a stop (the instance ended it: a cancel, a watchdog), takes
// the service down: its final message is sent and the isolate aborted, which
// ends every invocation in progress. `close()` aborts the isolate: the
// instance calls it when it lets go of the service, so nothing a library
// queued runs afterwards.
import { WorkerEntrypoint } from "cloudflare:workers";
import * as workers from "cloudflare:workers";
import service from "clax-service.js";

const apply = Reflect.apply;
const parse = JSON.parse;
const stringify = JSON.stringify;
const defineProperty = Object.defineProperty;
const create = Object.create;
const getPrototypeOf = Object.getPrototypeOf;
const setPrototypeOf = Object.setPrototypeOf;
const hasOwn = Object.hasOwn;
const ObjectPrototype = Object.prototype;
const isArray = Array.isArray;
const push = Array.prototype.push;
const charCodeAt = String.prototype.charCodeAt;
const toStringFn = String;
const PromiseCtor = Promise;
const promiseResolve = Promise.resolve;
const then = Promise.prototype.then;
const TypeErrorCtor = TypeError;
const setTimeoutFn = globalThis.setTimeout;
const abortIsolate = typeof workers.abortIsolate === "function" ? workers.abortIsolate : undefined;
const importModule = (path) => import(path);

const AMBIENT = [
  "fetch", "connect", "setTimeout", "setInterval", "clearTimeout", "clearInterval",
  "setImmediate", "clearImmediate", "scheduler", "caches", "WebSocket", "WebSocketPair",
  "EventSource", "XMLHttpRequest", "navigator", "process", "Buffer", "global", "require",
];

const MAX_DEPTH = 127;

const hexDigit = (c) => (c >= 48 && c <= 57 ? c - 48 : c >= 65 && c <= 70 ? c - 55 : c >= 97 && c <= 102 ? c - 87 : -1);

// What the instance's serde_json makes of JSON text that JSON.stringify
// wrote: its UTF-8 length, and whether it parses back (driver.js's scan).
const scan = (text) => {
  let bytes = 0;
  let depth = 0;
  let ok = true;
  let inString = false;
  const n = text.length;
  const hexAt = (i) => {
    if (i + 4 > n) return -1;
    let v = 0;
    for (let k = 0; k < 4; k++) {
      const d = hexDigit(apply(charCodeAt, text, [i + k]));
      if (d < 0) return -1;
      v = v * 16 + d;
    }
    return v;
  };
  for (let i = 0; i < n; i++) {
    const c = apply(charCodeAt, text, [i]);
    if (c < 0x80) bytes += 1;
    else if (c < 0x800) bytes += 2;
    else if (c >= 0xd800 && c <= 0xdbff && i + 1 < n) {
      const d = apply(charCodeAt, text, [i + 1]);
      if (d >= 0xdc00 && d <= 0xdfff) {
        bytes += 4;
        i++;
        continue;
      }
      bytes += 3;
    } else bytes += 3;
    if (inString) {
      if (c === 34) inString = false;
      else if (c === 92) {
        const e = apply(charCodeAt, text, [i + 1]);
        bytes += 1;
        i++;
        if (e === 117) {
          const u = hexAt(i + 1);
          bytes += 4;
          i += 4;
          if (u >= 0xdc00 && u <= 0xdfff) ok = false;
          else if (u >= 0xd800 && u <= 0xdbff) {
            const low = apply(charCodeAt, text, [i + 1]) === 92 && apply(charCodeAt, text, [i + 2]) === 117 ? hexAt(i + 3) : -1;
            if (low >= 0xdc00 && low <= 0xdfff) {
              bytes += 6;
              i += 6;
            } else ok = false;
          }
        }
      }
    } else if (c === 34) inString = true;
    else if (c === 91 || c === 123) {
      depth++;
      if (depth > MAX_DEPTH) ok = false;
    } else if (c === 93 || c === 125) depth--;
  }
  const out = create(null);
  out.bytes = bytes;
  out.ok = ok;
  return out;
};

const utf8Length = (s) => scan(s).bytes;
const list = () => setPrototypeOf([], null);

const record = (op, code, bytes) => {
  const r = create(null);
  r.op = op;
  r.code = code;
  r.bytes = bytes;
  return r;
};

// The invocations in progress, by the driver's own ID.
const invocations = create(null);
let nextInv = 1;
let api;

// Ends invocation `r`: the calls still queued never reach the host;
// `earlier` are records already taken from the queue and not yet sent.
// With `down`, the service is taken down after.
const finish = (r, result, earlier, down) => {
  if (r.finished) return;
  r.finished = true;
  delete invocations[r.id];
  const records = earlier === undefined ? list() : earlier;
  for (; r.head < r.queue.length; r.head++) {
    const item = r.queue[r.head];
    apply(push, records, [item.call ? record(item.op, "script_finished", item.bytes) : item.record]);
  }
  result.records = records;
  result.logs = r.logs;
  r.logs = list();
  const message = create(null);
  message.final = result;
  const text = stringify(message);
  try {
    apply(r.host, undefined, [text]);
  } catch (_) {
    // The request's own answer still carries it.
  }
  if (down && abortIsolate !== undefined) abortIsolate("the library service is down");
  r.resolve(text);
};

const natives = create(null);
natives.call = (inv, op, json) => {
  const r = invocations[inv];
  if (r === undefined || r.done || r.finished) throw new TypeErrorCtor("the library call has finished; this call was not made");
  if (r.opSet[op] !== true) throw new TypeErrorCtor("no operation " + stringify(toStringFn(op)));
  if (r.calls >= r.job.maxCalls) {
    const s = create(null);
    s.stop = "calls";
    finish(r, s, undefined, true);
    return -1;
  }
  r.calls++;
  let problem;
  let bytes = 0;
  if (typeof json === "string") {
    const s = scan(json);
    bytes = s.bytes;
    if (bytes > r.job.maxCallArgsBytes) {
      problem = "the arguments of " + op + " are " + bytes + " bytes of JSON; the limit is " + r.job.maxCallArgsBytes;
    } else if (!s.ok) {
      problem = "the arguments of " + op + " do not parse back from their JSON";
    } else {
      let value;
      try {
        value = parse(json);
      } catch (_) {
        problem = "the arguments of " + op + " do not parse back from their JSON";
      }
      if (problem === undefined && !isArray(value)) problem = "the arguments of " + op + " do not serialise as an array";
    }
  } else if (typeof json === "number") {
    bytes = json;
    problem = "the arguments of " + op + " are at least " + json + " bytes of JSON; the limit is " + r.job.maxCallArgsBytes;
  } else {
    problem = "the arguments of " + op + " have no JSON";
  }
  if (problem !== undefined) {
    const item = create(null);
    item.call = false;
    item.record = record(op, "invalid_args", bytes);
    apply(push, r.queue, [item]);
    throw new TypeErrorCtor(problem);
  }
  const item = create(null);
  item.call = true;
  item.id = r.nextId++;
  item.op = op;
  item.args = json;
  item.bytes = bytes;
  apply(push, r.queue, [item]);
  return item.id;
};
natives.log = (inv, line) => {
  const r = invocations[inv];
  if (r === undefined || r.logsFull) return;
  const text = typeof line === "string" ? line : "[unprintable]";
  const len = utf8Length(text);
  if (r.logBytes + len > r.job.maxLogBytes) {
    r.logsFull = true;
    apply(push, r.logs, [r.job.truncated]);
    return;
  }
  r.logBytes += len;
  apply(push, r.logs, [text]);
};
natives.done = (inv, ok, payload) => {
  const r = invocations[inv];
  if (r === undefined || r.done) return;
  r.done = true;
  const out = create(null);
  const d = create(null);
  d.ok = ok;
  d.payload = payload === undefined ? null : payload;
  out.done = d;
  finish(r, out);
};
natives.load = (pack) => {
  const loaded = create(null);
  loaded.done = importModule("./packs/" + pack + "/lib.js");
  loaded.namespace = undefined;
  return loaded;
};

// Sends what invocation `r` queued, up to its first call, once nothing is
// left to run (a timer's turn comes after every queued job), and settles
// that call with the host's answer (driver.js's step).
const step = (r) => {
  if (r.finished) return;
  const records = list();
  let next;
  while (r.head < r.queue.length) {
    const item = r.queue[r.head++];
    if (item.call) {
      next = item;
      break;
    }
    apply(push, records, [item.record]);
  }
  if (next === undefined) {
    const n = create(null);
    n.never = true;
    api.end(r.id);
    finish(r, n, records);
    return;
  }
  const message = create(null);
  message.records = records;
  message.logs = r.logs;
  r.logs = list();
  const c = create(null);
  c.op = next.op;
  c.args = next.args;
  c.bytes = next.bytes;
  message.call = c;
  const gone = (e) => {
    const g = create(null);
    g.gone = toStringFn(e);
    finish(r, g, undefined, true);
  };
  let answer;
  try {
    answer = apply(r.host, undefined, [stringify(message)]);
  } catch (e) {
    gone(e);
    return;
  }
  apply(then, apply(promiseResolve, PromiseCtor, [answer]), [
    (text) => {
      if (r.finished) return;
      let reply;
      try {
        reply = parse(text);
      } catch (e) {
        gone(e);
        return;
      }
      if (reply.stop !== undefined) {
        gone(reply.stop);
        return;
      }
      api.settle(r.id, next.id, reply.ok === true, reply.json);
      setTimeoutFn(() => step(r), 0);
    },
    gone,
  ]);
};

// The service's JavaScript, once, before any library is loaded: each
// pack's `clax`, the lockdown, and the ambient I/O globals gone.
const setUp = () => {
  if (api !== undefined) return;
  api = service(natives, PACKS);
  api.lockdown();
  for (let at = globalThis; at !== null && at !== ObjectPrototype; at = getPrototypeOf(at)) {
    for (let i = 0; i < AMBIENT.length; i++) {
      const name = AMBIENT[i];
      if (at !== globalThis && !hasOwn(at, name)) continue;
      try {
        if (at !== globalThis) delete at[name];
        if (at === globalThis || hasOwn(at, name)) {
          defineProperty(at, name, { value: undefined, writable: true, configurable: true });
        }
      } catch (_) {
        // The isolate has no network either way (globalOutbound: null).
      }
    }
  }
};

export class Service extends WorkerEntrypoint {
  invoke(jobText, host) {
    setUp();
    const job = parse(jobText);
    return new PromiseCtor((resolve) => {
      const r = create(null);
      r.id = nextInv++;
      r.job = job;
      r.host = host;
      r.resolve = resolve;
      r.opSet = create(null);
      for (let i = 0; i < job.ops.length; i++) r.opSet[job.ops[i]] = true;
      r.queue = list();
      r.head = 0;
      r.calls = 0;
      r.nextId = 0;
      r.done = false;
      r.finished = false;
      r.logs = list();
      r.logBytes = 0;
      r.logsFull = false;
      invocations[r.id] = r;
      setTimeoutFn(() => step(r), 0);
      api.invoke(r.id, job.pack, job.op, job.args, job.nowMs, job.seed, job.maxCallArgsBytes);
    });
  }

  close() {
    if (abortIsolate !== undefined) abortIsolate("the library service is closed");
  }
}

export default {
  fetch() {
    return new Response(null, { status: 404 });
  },
};
