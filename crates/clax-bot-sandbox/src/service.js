// The JavaScript every engine runs once in a library service
// (clax_bot_sandbox::SERVICE): the realm that holds a clax's pack libraries
// and answers their operations, one invocation after another.
//
// Called once as service(natives, packs) with:
//   natives.call(inv, op, json) -> id   queues one host call of invocation
//                                       `inv` (throws a TypeError for
//                                       arguments it refuses);
//   natives.log(inv, line)              keeps one log line of `inv`;
//   natives.done(inv, ok, payload)      reports how `inv` ended, as the
//                                       prelude's done(ok, payload) does;
//   natives.load(pack) -> {done, namespace}
//                                       loads and evaluates the module
//                                       `packs/<pack>/lib.js`: `done` a
//                                       promise settled once it is
//                                       evaluated (with its namespace, when
//                                       `namespace` is undefined);
//   packs                               {name: {ops, token}}: each pack's
//                                       `clax` operations, and the token
//                                       its module asks for its `clax` with.
// It returns { lockdown, invoke, settle, end }. Every built-in it uses after a
// library's code runs is captured here, before any can replace it.
//
// A module's first statement, which the engine writes on its first line,
// is `const clax = __claxPack(<name>, <token>);`: the global __claxPack,
// which no code can replace, gives a pack's `clax` only for its token,
// which only that module's text holds. A call of a pack's `clax` belongs
// to the one invocation of that pack in progress (at most one at a time:
// a pack's operation is never entered again while it runs, since
// dependencies form no cycle); with none in progress it rejects
// `script_finished`.
(natives, packs) => {
  "use strict";
  const apply = Reflect.apply;
  const stringify = JSON.stringify;
  const parse = JSON.parse;
  const toString = String;
  const ErrorCtor = Error;
  const TypeErrorCtor = TypeError;
  const EvalErrorCtor = EvalError;
  const PromiseCtor = Promise;
  const then = Promise.prototype.then;
  const promiseResolve = Promise.resolve;
  const create = Object.create;
  const freeze = Object.freeze;
  const defineProperty = Object.defineProperty;
  const getPrototypeOf = Object.getPrototypeOf;
  const WeakMapCtor = WeakMap;
  const weakGet = WeakMap.prototype.get;
  const weakSet = WeakMap.prototype.set;
  const indexOf = String.prototype.indexOf;
  const charCodeAt = String.prototype.charCodeAt;
  const split = String.prototype.split;
  const toWellFormed = String.prototype.toWellFormed;
  const regexpTest = RegExp.prototype.test;
  const FunctionCtor = Function;
  const AsyncFunction = getPrototypeOf(async function () {}).constructor;
  const GeneratorFunction = getPrototypeOf(function* () {}).constructor;
  const AsyncGeneratorFunction = getPrototypeOf(async function* () {}).constructor;
  const construct = Reflect.construct;
  const imul = Math.imul;
  const RealDate = Date;
  const dateToString = Date.prototype.toString;
  const hasOwn = Object.prototype.hasOwnProperty;
  const errorCtors = [Error, EvalError, RangeError, ReferenceError, SyntaxError, TypeError, URIError];
  if (typeof AggregateError === "function") errorCtors[errorCtors.length] = AggregateError;
  const nativeCall = natives.call;
  const nativeLog = natives.log;
  const nativeDone = natives.done;
  const nativeLoad = natives.load;

  const hostErrors = new WeakMapCtor();
  // The invocations in progress, by ID, and by pack; `stack` holds their
  // IDs, the one started last on top: its clock and random numbers are
  // what Date and Math.random give.
  const invocations = create(null);
  const live = create(null);
  const stack = [];
  // Each pack's operations, once its module is loaded.
  const tables = create(null);
  let last;

  const top = () => (stack.length === 0 ? last : invocations[stack[stack.length - 1]]);

  const wellFormed = (s) => (toWellFormed === undefined ? s : apply(toWellFormed, s, []));
  const toText = (x) => {
    if (typeof x === "string") return wellFormed(x);
    let s;
    try {
      s = stringify(x);
    } catch (_) {
      s = undefined;
    }
    if (s === undefined) {
      try {
        s = toString(x);
      } catch (_) {
        s = "[unprintable]";
      }
    }
    return wellFormed(s);
  };

  const hostError = (code, message, retryable) => {
    const e = new ErrorCtor(message);
    defineProperty(e, "name", { value: "HostError", writable: true, configurable: true });
    defineProperty(e, "code", { value: code, writable: true, configurable: true });
    defineProperty(e, "retryable", { value: retryable === true, writable: true, configurable: true });
    const info = create(null);
    info.code = code;
    info.message = message;
    apply(weakSet, hostErrors, [e, info]);
    return e;
  };

  // One pack's `clax`: a null-prototype namespace per segment, a function
  // per operation, and clax.error.
  const segment = /^[A-Za-z_$][A-Za-z0-9_$]*$/;
  const reservedSegment = (part) => {
    switch (part) {
      case "__proto__":
      case "constructor":
      case "prototype":
      case "then":
      case "toJSON":
      case "toString":
      case "toLocaleString":
      case "valueOf":
      case "hasOwnProperty":
      case "isPrototypeOf":
      case "propertyIsEnumerable":
      case "__defineGetter__":
      case "__defineSetter__":
      case "__lookupGetter__":
      case "__lookupSetter__":
        return true;
      default:
        return false;
    }
  };
  const opFunction = (pack, op) => (...args) =>
    new PromiseCtor((resolve, reject) => {
      const r = live[pack];
      if (r === undefined) {
        reject(hostError("script_finished", "the library call has finished; this call was not made"));
        return;
      }
      let json;
      try {
        json = stringify(args);
      } catch (_) {
        json = undefined;
      }
      if (typeof json === "string" && json.length > r.maxArgs) json = json.length;
      const id = nativeCall(r.id, op, json);
      const p = create(null);
      p.resolve = resolve;
      p.reject = reject;
      r.pending[id] = p;
    });
  const errorCode = /^[a-z][a-z0-9_]{0,63}$/;
  const claxError = (code, message) => {
    if (typeof code !== "string" || !apply(regexpTest, errorCode, [code])) {
      throw new TypeErrorCtor("clax.error: a code is lowercase letters, digits and _, starting with a letter, at most 64 bytes");
    }
    return hostError(code, typeof message === "string" ? message : code, false);
  };
  const claxOf = (pack, ops) => {
    const clax = create(null);
    for (let i = 0; i < ops.length; i++) {
      const op = ops[i];
      const parts = apply(split, op, ["."]);
      let at = clax;
      for (let j = 0; j < parts.length; j++) {
        const part = parts[j];
        if (!apply(regexpTest, segment, [part]) || (j === 0 && part === "error") || reservedSegment(part)) {
          throw new TypeErrorCtor("not a usable operation name: " + op);
        }
        if (j === parts.length - 1) {
          if (at[part] !== undefined) throw new TypeErrorCtor("operation listed twice or also a namespace: " + op);
          at[part] = opFunction(pack, op);
        } else {
          if (at[part] === undefined) at[part] = create(null);
          else if (typeof at[part] !== "object") throw new TypeErrorCtor("operation is also a namespace: " + op);
          at = at[part];
        }
      }
    }
    clax.error = claxError;
    return freeze(clax);
  };
  const claxes = create(null);
  const tokens = create(null);
  for (const name in packs) {
    if (!apply(hasOwn, packs, [name])) continue;
    claxes[name] = claxOf(name, packs[name].ops);
    tokens[name] = packs[name].token;
  }
  defineProperty(globalThis, "__claxPack", {
    value: (name, token) => {
      if (typeof name !== "string" || claxes[name] === undefined || typeof token !== "string" || tokens[name] !== token) {
        throw new TypeErrorCtor("no pack's clax for that token");
      }
      return claxes[name];
    },
    writable: false,
    enumerable: false,
    configurable: false,
  });

  const consoleObject = create(null);
  consoleObject.log = (...args) => {
    let line = "";
    for (let i = 0; i < args.length; i++) line += (i === 0 ? "" : " ") + toText(args[i]);
    const r = top();
    if (r !== undefined && !r.finished) nativeLog(r.id, line);
  };
  defineProperty(globalThis, "console", { value: consoleObject, writable: true, configurable: true });

  // The line of `file` named first in a stack: a module's line is the
  // library's own.
  const lineOf = (stack, file) => {
    if (typeof stack !== "string") return undefined;
    const key = file + ":";
    for (let i = apply(indexOf, stack, [key]); i >= 0; i = apply(indexOf, stack, [key, i + 1])) {
      let n = 0;
      let digits = 0;
      for (let k = i + key.length; k < stack.length; k++) {
        const c = apply(charCodeAt, stack, [k]);
        if (c < 48 || c > 57) break;
        n = n * 10 + (c - 48);
        digits++;
      }
      if (digits > 0) return n > 0 ? n : undefined;
    }
    return undefined;
  };
  const describe = (e, file) => {
    const out = create(null);
    out.name = "";
    out.message = "";
    out.host = false;
    try {
      const info = typeof e === "object" && e !== null ? apply(weakGet, hostErrors, [e]) : undefined;
      if (info !== undefined) {
        out.name = "HostError";
        out.message = info.message;
        out.code = info.code;
        out.host = true;
      } else if (e instanceof ErrorCtor) {
        out.name = toText(e.name === undefined ? "" : e.name);
        out.message = toText(e.message === undefined ? "" : e.message);
        const line = lineOf(e.stack, file);
        if (line !== undefined) out.line = line;
      } else {
        out.message = toText(e);
      }
    } catch (_) {
      out.name = "";
      out.message = "[a thrown value that could not be read]";
    }
    return stringify(out);
  };

  // Code generation from strings off, no stack hands out a function, and
  // the clock and random numbers those of the invocation started last.
  const lockdown = () => {
    const refuse = () => {
      throw new EvalErrorCtor("code generation from strings is disabled");
    };
    for (const F of [FunctionCtor, AsyncFunction, GeneratorFunction, AsyncGeneratorFunction]) {
      const thrower = function () {
        refuse();
      };
      defineProperty(thrower, "prototype", { value: F.prototype, writable: false });
      defineProperty(F.prototype, "constructor", { value: thrower, writable: true, configurable: true });
      if (F === FunctionCtor) defineProperty(globalThis, "Function", { value: thrower, writable: true, configurable: true });
    }
    const noEval = function () {
      refuse();
    };
    defineProperty(globalThis, "eval", { value: noEval, writable: true, configurable: true });
    delete globalThis.InternalError;
    for (let i = 0; i < errorCtors.length; i++) {
      const C = errorCtors[i];
      if (C === ErrorCtor || apply(hasOwn, C, ["prepareStackTrace"])) {
        defineProperty(C, "prepareStackTrace", { value: undefined, writable: false, enumerable: false, configurable: false });
      }
    }
    const now = () => {
      const r = top();
      return r === undefined ? 0 : r.nowMs;
    };
    const FrozenDate = function Date(...args) {
      if (new.target === undefined) return apply(dateToString, construct(RealDate, [now()]), []);
      return construct(RealDate, args.length === 0 ? [now()] : args, new.target);
    };
    defineProperty(FrozenDate, "prototype", { value: RealDate.prototype, writable: false });
    defineProperty(RealDate.prototype, "constructor", { value: FrozenDate, writable: true, configurable: true });
    FrozenDate.now = () => now();
    FrozenDate.parse = RealDate.parse;
    FrozenDate.UTC = RealDate.UTC;
    defineProperty(globalThis, "Date", { value: FrozenDate, writable: true, configurable: true });
    const frozenPerformance = create(null);
    defineProperty(frozenPerformance, "timeOrigin", { get: () => now(), enumerable: true });
    frozenPerformance.now = () => 0;
    freeze(frozenPerformance);
    defineProperty(globalThis, "performance", { value: frozenPerformance, writable: true, configurable: true });
    if (typeof Intl === "object" && Intl !== null && typeof Intl.DateTimeFormat === "function") {
      const proto = Intl.DateTimeFormat.prototype;
      const formatOf = Object.getOwnPropertyDescriptor(proto, "format").get;
      const toParts = proto.formatToParts;
      const when = (d) => (d === undefined ? now() : d);
      defineProperty(proto, "format", {
        get() {
          const f = apply(formatOf, this, []);
          return (d) => f(when(d));
        },
        configurable: true,
      });
      defineProperty(proto, "formatToParts", {
        value: function formatToParts(d) {
          return apply(toParts, this, [when(d)]);
        },
        writable: true,
        configurable: true,
      });
    }
    if (typeof globalThis.crypto !== "undefined") {
      defineProperty(globalThis, "crypto", { value: undefined, writable: true, configurable: true });
    }
    // Each invocation's own sequence from its own seed.
    const random = () => {
      const r = top();
      if (r === undefined) return 0;
      r.random = (r.random + 0x6d2b79f5) >>> 0;
      let t = r.random;
      t = imul(t ^ (t >>> 15), t | 1);
      t ^= t + imul(t ^ (t >>> 7), t | 61);
      return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
    };
    defineProperty(Math, "random", { value: random, writable: true, configurable: true });
  };

  // Starts invocation `inv`: operation `op` of `pack` on the JSON text
  // `args` of its arguments, its clock at `nowMs`, its random numbers from
  // `seed`, its calls' arguments at most `maxArgs` characters before the
  // engine measures them; its end is reported through done(inv, …).
  const invoke = (inv, pack, op, args, nowMs, seed, maxArgs) => {
    const file = "packs/" + pack + "/lib.js";
    if (live[pack] !== undefined) {
      nativeDone(inv, false, describe(new TypeErrorCtor("the library of " + pack + " was called while one of its operations runs: dependencies form no cycle"), file));
      return;
    }
    const r = create(null);
    r.id = inv;
    r.pack = pack;
    r.pending = create(null);
    r.finished = false;
    r.nowMs = nowMs;
    r.random = seed >>> 0;
    r.maxArgs = maxArgs;
    invocations[inv] = r;
    live[pack] = r;
    stack[stack.length] = inv;
    const ended = (ok, payload) => {
      if (r.finished) return;
      end(inv);
      nativeDone(inv, ok, payload);
    };
    const run = (table) => {
      const f = table !== undefined && apply(hasOwn, table, [op]) ? table[op] : undefined;
      if (typeof f !== "function") throw new TypeErrorCtor("no library operation " + op + " in " + file);
      return apply(f, undefined, parse(args));
    };
    let p;
    try {
      p = tables[pack] !== undefined
        ? run(tables[pack])
        : (() => {
            const loaded = nativeLoad(pack);
            const namespace = loaded.namespace;
            return apply(then, apply(promiseResolve, PromiseCtor, [loaded.done]), [
              (v) => {
                tables[pack] = (namespace === undefined ? v : namespace).default;
                return run(tables[pack]);
              },
            ]);
          })();
    } catch (e) {
      ended(false, describe(e, file));
      return;
    }
    apply(then, apply(promiseResolve, PromiseCtor, [p]), [
      (v) => {
        let j;
        try {
          j = stringify(v);
        } catch (e) {
          ended(false, describe(e, file));
          return;
        }
        ended(true, j);
      },
      (e) => ended(false, describe(e, file)),
    ]);
  };

  // Ends invocation `inv` where it stands: its pack's `clax` answers it
  // no more, and its body, should it settle later, reports nothing. The
  // engine calls it for one whose body never settles.
  const end = (inv) => {
    const r = invocations[inv];
    if (r === undefined || r.finished) return;
    r.finished = true;
    if (live[r.pack] === r) delete live[r.pack];
    delete invocations[inv];
    for (let i = stack.length - 1; i >= 0; i--) {
      if (stack[i] === inv) {
        for (let k = i; k < stack.length - 1; k++) stack[k] = stack[k + 1];
        stack.length = stack.length - 1;
        break;
      }
    }
    last = r;
  };

  const settle = (inv, id, ok, json) => {
    const r = invocations[inv];
    if (r === undefined) return;
    const p = r.pending[id];
    if (p === undefined) return;
    delete r.pending[id];
    if (ok) {
      p.resolve(parse(json));
      return;
    }
    const h = parse(json);
    p.reject(hostError(h.code, h.message, h.retryable));
  };

  const api = create(null);
  api.lockdown = lockdown;
  api.invoke = invoke;
  api.settle = settle;
  api.end = end;
  return api;
};
