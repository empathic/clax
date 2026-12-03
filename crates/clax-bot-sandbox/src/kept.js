  // The global `kept`, for a script given a snapshot of a long-lived state
  // (clax_bot_sandbox::KEPT_PRELUDE, spliced into the prelude in place of its
  // marker line by clax_bot_sandbox::prelude_for; the crate docs, "Long-lived
  // state"). It runs inside the prelude's function, so it uses the prelude's
  // own captured built-ins, `call`, `pending`, `finished` and `hostError`.
  if (typeof options.kept === "string") {
    const ProxyCtor = Proxy;
    const freeze = Object.freeze;
    const keysOf = Object.keys;
    const symbolsOf = Object.getOwnPropertySymbols;
    const setPrototypeOf = Object.setPrototypeOf;
    const hasOwnProperty = Object.prototype.hasOwnProperty;
    const isArray = Array.isArray;
    const isFinite = Number.isFinite;
    const isSafeInteger = Number.isSafeInteger;
    const WeakSetCtor = WeakSet;
    const weakSetHas = WeakSet.prototype.has;
    const weakSetAdd = WeakSet.prototype.add;
    const reflectGet = Reflect.get;
    const reflectSet = Reflect.set;
    const reflectHas = Reflect.has;
    const reflectOwnKeys = Reflect.ownKeys;
    const reflectDescriptor = Reflect.getOwnPropertyDescriptor;
    const reflectIsExtensible = Reflect.isExtensible;
    const reflectPreventExtensions = Reflect.preventExtensions;
    const reflectDelete = Reflect.deleteProperty;
    const reflectDefine = Reflect.defineProperty;
    const reflectSetPrototypeOf = Reflect.setPrototypeOf;
    const ObjectPrototype = Object.prototype;
    const ArrayPrototype = Array.prototype;
    // MAX_KEPT_PART_BYTES, MAX_KEPT_DEPTH, KEPT_READ and KEPT_COMMIT in lib.rs.
    const MAX_PART_BYTES = 65536;
    const MAX_DEPTH = 64;
    const READ = "kept.read";
    const COMMIT = "kept.commit";
    const maxCalls = options.maxCalls;
    if (typeof maxCalls !== "number") throw new TypeErrorCtor("a script given a snapshot needs options.maxCalls");

    // Every call the script makes, its own and these, counted as the native
    // `call` counts them (before it checks the arguments), so that a try is
    // started only when the calls left cover it: the call past the limit
    // ends the script uncatchably.
    let made = 0;
    // The calls of the tries under way not yet made.
    let held = 0;
    const nativeCall = call;
    call = (op, json) => {
      made++;
      return nativeCall(op, json);
    };

    const list = () => setPrototypeOf([], null);

    // One segment of the store's grammar (clax_bot_sandbox::kept_part_ok):
    // 1 to 200 bytes of ASCII letters, digits and _ - . ~ : @ +, not . or ..
    const segmentOk = (s) => {
      if (typeof s !== "string" || s.length < 1 || s.length > 200 || s === "." || s === "..") return false;
      for (let i = 0; i < s.length; i++) {
        const c = apply(charCodeAt, s, [i]);
        const ok =
          (c >= 48 && c <= 57) || (c >= 65 && c <= 90) || (c >= 97 && c <= 122) ||
          c === 95 || c === 45 || c === 46 || c === 126 || c === 58 || c === 64 || c === 43;
        if (!ok) return false;
      }
      return true;
    };
    const partOk = (s) => segmentOk(s) && s !== "update" && s !== "then";

    // Whether `s` has no lone surrogate (what serde_json would refuse).
    const wellFormedText = (s) => {
      for (let i = 0; i < s.length; i++) {
        const c = apply(charCodeAt, s, [i]);
        if (c >= 0xd800 && c <= 0xdbff) {
          const d = i + 1 < s.length ? apply(charCodeAt, s, [i + 1]) : 0;
          if (d < 0xdc00 || d > 0xdfff) return false;
          i++;
        } else if (c >= 0xdc00 && c <= 0xdfff) return false;
      }
      return true;
    };
    // The UTF-8 length of well-formed text.
    const utf8Bytes = (s) => {
      let n = 0;
      for (let i = 0; i < s.length; i++) {
        const c = apply(charCodeAt, s, [i]);
        if (c < 0x80) n += 1;
        else if (c < 0x800) n += 2;
        else if (c >= 0xd800 && c <= 0xdbff) {
          n += 4;
          i++;
        } else n += 3;
      }
      return n;
    };
    const identifier = (s) => {
      if (s.length === 0) return false;
      for (let i = 0; i < s.length; i++) {
        const c = apply(charCodeAt, s, [i]);
        const letter = (c >= 65 && c <= 90) || (c >= 97 && c <= 122) || c === 95 || c === 36;
        if (!letter && (i === 0 || c < 48 || c > 57)) return false;
      }
      return true;
    };
    const member = (path, key) => (identifier(key) ? path + "." + key : path + "[" + stringify(key) + "]");

    // The snapshot: every array and object of it is reached only through
    // its wrapper, a Proxy whose traps make every write to it throw a
    // TypeError, in sloppy-mode code as in strict. The parsed data is the
    // Proxies' targets, never handed out. A target is made ready the first
    // time any trap of its wrapper runs: each member replaced by its own
    // member's wrapper (made then, without walking further), and frozen. So a
    // run pays for what the script reaches, and a wrapper, once made, is the
    // only one of its object (`kept.x.y === kept.x.y`). A target is marked
    // ready only once its members and its freezing are done, and a wrapper
    // is never wrapped again, so a `ready` cut short (a RangeError at the
    // stack's limit) is finished by the next without harm. Both checks are
    // a lookup, whatever the size of the object.
    const wrappers = new WeakMapCtor();
    const isWrapper = new WeakSetCtor();
    const isReady = new WeakSetCtor();
    const readOnly = () => {
      throw new TypeErrorCtor("kept is read-only: change it with kept.update");
    };
    const guard = create(null);
    const wrap = (v) => {
      if (typeof v !== "object" || v === null || apply(weakSetHas, isWrapper, [v])) return v;
      let w = apply(weakGet, wrappers, [v]);
      if (w === undefined) {
        w = new ProxyCtor(v, guard);
        apply(weakSet, wrappers, [v, w]);
        apply(weakSetAdd, isWrapper, [w]);
      }
      return w;
    };
    const ready = (t) => {
      if (!apply(weakSetHas, isReady, [t])) {
        const names = keysOf(t);
        for (let i = 0; i < names.length; i++) {
          const k = names[i];
          defineProperty(t, k, { value: wrap(t[k]), writable: false, enumerable: true, configurable: false });
        }
        freeze(t);
        apply(weakSetAdd, isReady, [t]);
      }
      return t;
    };
    guard.get = (t, k, r) => reflectGet(ready(t), k, r);
    guard.has = (t, k) => reflectHas(ready(t), k);
    guard.ownKeys = (t) => reflectOwnKeys(ready(t));
    guard.getOwnPropertyDescriptor = (t, k) => reflectDescriptor(ready(t), k);
    guard.isExtensible = (t) => reflectIsExtensible(ready(t));
    guard.preventExtensions = (t) => reflectPreventExtensions(ready(t));
    // Only a write to the wrapper itself throws: one to an object that
    // merely inherits from it goes as it would past a frozen object.
    guard.set = (t, k, v, r) => {
      ready(t);
      if (r === apply(weakGet, wrappers, [t])) readOnly();
      return reflectSet(t, k, v, r);
    };
    guard.deleteProperty = (t, k) => {
      if (!reflectDelete(ready(t), k)) readOnly();
      return true;
    };
    guard.defineProperty = (t, k, d) => {
      if (!reflectDefine(ready(t), k, d)) readOnly();
      return true;
    };
    guard.setPrototypeOf = (t, p) => {
      if (!reflectSetPrototypeOf(ready(t), p)) readOnly();
      return true;
    };
    // What `update` resolves with: plain data, deep-frozen.
    const frozen = (v) => {
      if (typeof v === "object" && v !== null) {
        const names = keysOf(v);
        for (let i = 0; i < names.length; i++) frozen(v[names[i]]);
        freeze(v);
      }
      return v;
    };

    const refuse = (path, why) => {
      throw hostError("invalid", "kept.update: " + path + " " + why, false);
    };
    const kindOf = (proto) => {
      try {
        const c = proto.constructor;
        const name = typeof c === "function" ? c.name : undefined;
        if (typeof name === "string" && name !== "") {
          const first = apply(charCodeAt, name, [0]) | 32;
          const vowel = first === 97 || first === 101 || first === 105 || first === 111 || first === 117;
          return (vowel ? "an " : "a ") + name;
        }
      } catch (_) {
        // Named generically below.
      }
      return "an object";
    };
    // The JSON text of the part `name`'s new value, written here from
    // primitives (never through a toJSON or a prototype the script can
    // reach), or a refusal naming the path and why. It stops as soon as the
    // text passes MAX_PART_BYTES, so no value costs more than that to refuse.
    const encodePart = (name, value) => {
      let room = MAX_PART_BYTES;
      const over = () =>
        refuse(name, "is over " + MAX_PART_BYTES + " bytes of JSON; a part is at most " + MAX_PART_BYTES);
      const spend = (s) => {
        room -= utf8Bytes(s);
        if (room < 0) over();
        return s;
      };
      const stack = list();
      // `v` at `path`, at level `depth`; `stack` holds the objects that
      // contain it.
      const encode = (v, path, depth) => {
        switch (typeof v) {
          case "string":
            // Each UTF-16 unit is at least one byte of UTF-8: a longer
            // string is refused before it is copied.
            if (v.length > room) over();
            if (!wellFormedText(v)) refuse(path, "is a string with a lone surrogate, which JSON cannot hold");
            return spend(stringify(v));
          case "number":
            if (!isFinite(v)) refuse(path, "is " + toString(v) + ", a number JSON cannot hold");
            return spend(stringify(v));
          case "boolean":
            return spend(v ? "true" : "false");
          case "undefined":
            refuse(path, "is undefined, which an array cannot hold in JSON");
            break;
          case "function":
            refuse(path, "is a function");
            break;
          case "symbol":
            refuse(path, "is a symbol");
            break;
          case "bigint":
            refuse(path, "is a bigint");
            break;
          case "object":
            break;
          default:
            refuse(path, "is not a JSON value");
        }
        if (v === null) return spend("null");
        for (let i = 0; i < stack.length; i++) {
          if (stack[i] === v) refuse(path, "is an object that contains itself (a cycle)");
        }
        if (depth > MAX_DEPTH) refuse(path, "is nested deeper than " + MAX_DEPTH + " levels");
        const proto = getPrototypeOf(v);
        stack[stack.length] = v;
        let out;
        if (isArray(v)) {
          if (proto !== ArrayPrototype) refuse(path, "is " + kindOf(proto) + ", not a plain array");
          const n = v.length;
          // Two bytes of brackets, and a comma between elements.
          if (n > room) over();
          if (keysOf(v).length > n) refuse(path, "is an array with members besides its elements");
          out = spend("[");
          for (let i = 0; i < n; i++) {
            if (i > 0) out += spend(",");
            out += encode(v[i], path + "[" + i + "]", depth + 1);
          }
          out += spend("]");
        } else {
          if (proto !== ObjectPrototype && proto !== null) refuse(path, "is " + kindOf(proto) + ", not a plain object");
          if (symbolsOf(v).length > 0) refuse(path, "has a member keyed by a symbol");
          const names = keysOf(v);
          out = spend("{");
          let first = true;
          for (let i = 0; i < names.length; i++) {
            const k = names[i];
            if (k === "$clax") refuse(member(path, k), "is named $clax, which Clax keeps for its own values");
            const m = v[k];
            // Left out, as JSON.stringify leaves it out.
            if (m === undefined) continue;
            // Before the name goes into a path: a refusal's message is no
            // longer than the bound either.
            if (k.length > room) over();
            const at = member(path, k);
            if (!wellFormedText(k)) refuse(at, "has a name with a lone surrogate, which JSON cannot hold");
            out += spend((first ? "" : ",") + stringify(k) + ":");
            out += encode(m, at, depth + 1);
            first = false;
          }
          out += spend("}");
        }
        stack.length = stack.length - 1;
        return out;
      };
      return encode(value, name, 1);
    };
    // A JSON array of strings, of numbers or null, or of booleans.
    const jsonList = (items) => {
      let out = "[";
      for (let i = 0; i < items.length; i++) {
        const x = items[i];
        out += (i === 0 ? "" : ",") + (x === null ? "null" : typeof x === "boolean" ? (x ? "true" : "false") : stringify(x));
      }
      return out + "]";
    };
    const messageOf = (e) => {
      try {
        if (typeof e === "object" && e !== null && typeof e.message === "string") return e.message;
      } catch (_) {
        // Below.
      }
      return "the call was refused";
    };
    const malformed = (op) =>
      hostError("internal", "kept.update: " + op + " answered in a shape the sandbox does not take", false);

    const update = (parts, fn) =>
      new PromiseCtor((resolve, reject) => {
        const one = typeof parts === "string";
        const names = list();
        if (one) names[0] = parts;
        else if (isArray(parts)) {
          const n = parts.length;
          for (let i = 0; i < n; i++) names[i] = parts[i];
        } else throw new TypeErrorCtor("kept.update: name a part, or an array of parts");
        if (names.length === 0) throw new TypeErrorCtor("kept.update: name at least one part");
        const seen = create(null);
        for (let i = 0; i < names.length; i++) {
          const name = names[i];
          if (typeof name !== "string") throw new TypeErrorCtor("kept.update: a part's name is a string");
          if (!partOk(name)) {
            throw new TypeErrorCtor(
              "kept.update: " + stringify(name) +
                " is not a part's name: 1 to 200 ASCII letters, digits and _ - . ~ : @ +, not . or .., update or then",
            );
          }
          if (seen[name] === true) throw new TypeErrorCtor("kept.update: " + stringify(name) + " is named twice");
          seen[name] = true;
        }
        if (typeof fn !== "function") throw new TypeErrorCtor("kept.update: the second argument is a function");
        const n = names.length;
        const namesJson = jsonList(names);

        const attempt = () => {
          if (finished) {
            reject(hostError("script_finished", "the script has finished; this call was not made"));
            return;
          }
          if (maxCalls - made - held < 2) {
            reject(hostError("conflict", "kept.update: the script's remaining host calls cannot cover another try", false));
            return;
          }
          held += 2;
          let holding = 2;
          const release = () => {
            held -= holding;
            holding = 0;
          };
          const fail = (e) => {
            release();
            reject(e);
          };
          // One host call of this try: `onOk` takes its answer, and what
          // it throws rejects the update.
          const ask = (op, json, onOk, onErr) => {
            held--;
            holding--;
            if (made >= maxCalls) {
              fail(hostError("conflict", "kept.update: the script's remaining host calls cannot cover another try", false));
              return;
            }
            const bytes = utf8Bytes(json);
            let id;
            try {
              id = call(op, bytes > maxArgs ? bytes : json);
            } catch (e) {
              fail(hostError("invalid", "kept.update: " + messageOf(e), false));
              return;
            }
            const p = create(null);
            p.resolve = (answer) => {
              try {
                onOk(answer);
              } catch (e) {
                fail(e);
              }
            };
            p.reject = onErr;
            pending[id] = p;
          };
          ask(
            READ,
            "[" + namesJson + "]",
            (answer) => {
              if (!isArray(answer) || answer.length !== n) throw malformed(READ);
              const versions = list();
              const values = [];
              for (let i = 0; i < n; i++) {
                const a = answer[i];
                if (typeof a !== "object" || a === null || a.part !== names[i]) throw malformed(READ);
                const version = a.version;
                if (version === null) {
                  versions[i] = null;
                  defineProperty(values, i, { value: undefined, writable: true, enumerable: true, configurable: true });
                } else if (isSafeInteger(version) && apply(hasOwnProperty, a, ["value"])) {
                  versions[i] = version;
                  defineProperty(values, i, { value: a.value, writable: true, enumerable: true, configurable: true });
                } else throw malformed(READ);
              }
              const returned = one ? apply(fn, undefined, [values[0]]) : apply(fn, undefined, [values]);
              if ((typeof returned === "object" && returned !== null) || typeof returned === "function") {
                if (typeof returned.then === "function") {
                  throw new TypeErrorCtor("kept.update: the function returned a promise or another thenable; it must be synchronous");
                }
              }
              const news = list();
              if (one) news[0] = returned;
              else {
                if (!isArray(returned)) {
                  throw new TypeErrorCtor("kept.update: the function returns an array of one new value for each part, in order");
                }
                const m = returned.length;
                if (m !== n) {
                  throw new TypeErrorCtor(
                    "kept.update: the function returned " + m + " values for " + n + " parts; it returns one for each, in order",
                  );
                }
                for (let i = 0; i < n; i++) news[i] = returned[i];
              }
              const texts = list();
              const deletes = list();
              for (let i = 0; i < n; i++) {
                if (news[i] === undefined) {
                  texts[i] = null;
                  deletes[i] = true;
                  continue;
                }
                texts[i] = encodePart(names[i], news[i]);
                deletes[i] = false;
              }
              let valuesJson = "[";
              for (let i = 0; i < n; i++) valuesJson += (i === 0 ? "" : ",") + (texts[i] === null ? "null" : texts[i]);
              valuesJson += "]";
              const args = "[" + namesJson + "," + jsonList(versions) + "," + valuesJson + "," + jsonList(deletes) + "]";
              ask(
                COMMIT,
                args,
                (committed) => {
                  if (!isArray(committed) || committed.length !== n) throw malformed(COMMIT);
                  for (let i = 0; i < n; i++) {
                    if (committed[i] !== null && !isSafeInteger(committed[i])) throw malformed(COMMIT);
                  }
                  release();
                  if (one) {
                    resolve(texts[0] === null ? undefined : frozen(parse(texts[0])));
                    return;
                  }
                  const out = [];
                  for (let i = 0; i < n; i++) {
                    const value = texts[i] === null ? undefined : frozen(parse(texts[i]));
                    defineProperty(out, i, { value, writable: true, enumerable: true, configurable: true });
                  }
                  resolve(freeze(out));
                },
                (e) => {
                  release();
                  const info = apply(weakGet, hostErrors, [e]);
                  if (info !== undefined && info.code === "conflict") attempt();
                  else reject(e);
                },
              );
            },
            fail,
          );
        };
        attempt();
      });
    freeze(update);

    // The snapshot's wire form: an object from each part's name to the
    // part's JSON text (Script::kept). A part stays text until the script
    // first reads it: each is an accessor of `kept` that parses and wraps
    // its part then, and keeps what it made. Its names, `in` and
    // Object.keys need no part parsed.
    const texts = parse(options.kept);
    if (typeof texts !== "object" || texts === null || isArray(texts)) {
      throw new TypeErrorCtor("the snapshot of a long-lived state is a JSON object");
    }
    const top = create(null);
    const parsed = create(null);
    const isParsed = create(null);
    const partNames = keysOf(texts);
    for (let i = 0; i < partNames.length; i++) {
      const name = partNames[i];
      if (!partOk(name)) throw new TypeErrorCtor("not a usable part name: " + stringify(name));
      if (typeof texts[name] !== "string") throw new TypeErrorCtor("a part of the snapshot is JSON text: " + stringify(name));
      const part = () => {
        if (isParsed[name] !== true) {
          parsed[name] = wrap(parse(texts[name]));
          isParsed[name] = true;
        }
        return parsed[name];
      };
      defineProperty(top, name, { get: part, enumerable: true, configurable: false });
    }
    defineProperty(top, "update", { value: update });
    freeze(top);
    // Never made ready: that would read every part.
    apply(weakSetAdd, isReady, [top]);
    const keptProxy = wrap(top);
    defineProperty(globalThis, "kept", { get: () => keptProxy, set: readOnly, configurable: false });
  }
