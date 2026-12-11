//! The conformance suite of library services (the crate docs, "Library
//! services"): what every [`Sandbox::serve`] holds to, run against each
//! engine (`clax-bot-js` natively, the Worker Loader sandbox under
//! workerd). Each case makes its own service of small modules written
//! as `clax_pack_run` writes a library's (S′ and a default export), so
//! this crate needs no pack.
//!
//! Some cases document behaviour rather than forbid it: what a module
//! keeps is seen by its later calls while the service lives
//! ([`a_module_keeps_its_memory_while_the_service_lives`]).

use super::{
    CancelToken, Determinism, ErrorKind, Host, HostError, Invocation, Limits, Sandbox,
    ScriptOutcome, Service, ServiceModule, ServiceSpec, seeded_random,
};
use serde_json::{Value, json};
use std::sync::Mutex;

/// One case: its name and what it runs.
pub struct ServiceCase {
    pub name: &'static str,
    run: for<'a> fn(&'a dyn Sandbox) -> CaseFuture<'a>,
}

#[cfg(not(target_arch = "wasm32"))]
type CaseFuture<'a> =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send + 'a>>;
#[cfg(target_arch = "wasm32")]
type CaseFuture<'a> = std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + 'a>>;

impl ServiceCase {
    /// Runs the case on `sandbox`.
    pub async fn check(&self, sandbox: &dyn Sandbox) -> Result<(), String> {
        (self.run)(sandbox).await
    }
}

/// The module of pack `pack` whose `clax` has `ops`, its text `source`.
fn module(pack: &str, ops: &[&str], source: &str) -> ServiceModule {
    ServiceModule {
        pack: pack.into(),
        source: source.into(),
        ops: ops.iter().map(|o| (*o).to_string()).collect(),
    }
}

fn spec(modules: Vec<ServiceModule>) -> ServiceSpec {
    ServiceSpec {
        modules,
        limits: Limits::default(),
    }
}

fn call(pack: &str, op: &str, args: Value) -> Invocation {
    Invocation {
        pack: pack.into(),
        op: op.into(),
        args,
        determinism: Determinism { now_ms: 0, seed: 0 },
    }
}

/// A host that answers every call with `{"op": <op>, "args": <args>}`,
/// noting each.
#[derive(Default)]
struct Echo {
    seen: Mutex<Vec<String>>,
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl Host for Echo {
    async fn call(&self, op: &str, args: Value) -> Result<Value, HostError> {
        self.seen
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(op.to_string());
        Ok(json!({"op": op, "args": args}))
    }
}

/// A host that answers a call `<pack>.<op>` by invoking it on `service`
/// with `determinism`, under `limits` and `cancel`, as a library's host
/// answers a dependency's call. A call `db.<op>` it answers as [`Echo`]
/// does, or, with `hold` set, cancels that token and never answers.
struct Nesting<'a> {
    service: &'a dyn Service,
    determinism: Determinism,
    limits: Limits,
    cancel: CancelToken,
    hold: Option<CancelToken>,
}

impl<'a> Nesting<'a> {
    fn new(service: &'a dyn Service, determinism: Determinism) -> Nesting<'a> {
        Nesting {
            service,
            determinism,
            limits: Limits::default(),
            cancel: CancelToken::new(),
            hold: None,
        }
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl Host for Nesting<'_> {
    async fn call(&self, op: &str, args: Value) -> Result<Value, HostError> {
        let (pack, name) = op.split_once('.').unwrap_or((op, ""));
        if pack == "db" {
            return Cancelling {
                token: self.hold.clone(),
                hold: self.hold.is_some(),
            }
            .call(op, args)
            .await;
        }
        let inv = Invocation {
            pack: pack.into(),
            op: name.into(),
            args,
            determinism: self.determinism,
        };
        let out = self
            .service
            .invoke(&inv, self, &self.limits, &self.cancel)
            .await;
        match (out.value, out.error) {
            (_, Some(e)) => Err(HostError::new("provider_error", e.message)),
            (v, None) => Ok(v.unwrap_or(Value::Null)),
        }
    }
}

async fn invoke(service: &dyn Service, inv: &Invocation, host: &dyn Host) -> ScriptOutcome {
    service
        .invoke(inv, host, &Limits::default(), &CancelToken::new())
        .await
}

/// That `out` returned `want`.
fn value(out: &ScriptOutcome, want: &Value) -> Result<(), String> {
    match (&out.value, &out.error) {
        (Some(v), None) if v == want => Ok(()),
        _ => Err(format!(
            "expected {want}, got {:?} {:?}",
            out.value, out.error
        )),
    }
}

/// That `out` ended with `kind`, its message holding `holds`.
fn error(out: &ScriptOutcome, kind: ErrorKind, holds: &str) -> Result<(), String> {
    match &out.error {
        Some(e) if e.kind == kind && e.message.contains(holds) => Ok(()),
        _ => Err(format!(
            "expected {kind:?} holding {holds:?}, got {:?} {:?}",
            out.value, out.error
        )),
    }
}

fn starts(service: &dyn Service, want: u32) -> Result<(), String> {
    let got = service.starts();
    if got == want {
        Ok(())
    } else {
        Err(format!("the service started {got} times, not {want}"))
    }
}

const COUNTER: &str = "let n = 0;\nasync function inc() { return ++n; }\nasync function spend() { await clax.db.get(1); await clax.db.get(2); return 2; }\nexport default { __proto__: null, inc, spend };\n";

/// What a module keeps is seen by its later calls while the service
/// lives; the service starts once, at its first invocation.
pub fn a_module_keeps_its_memory_while_the_service_lives() -> ServiceCase {
    ServiceCase {
        name: "a_module_keeps_its_memory_while_the_service_lives",
        run: |sandbox| {
            Box::pin(async move {
                let service = sandbox.serve(spec(vec![module("a", &["db.get"], COUNTER)]));
                starts(&*service, 0)?;
                for n in 1..=3 {
                    value(
                        &invoke(&*service, &call("a", "inc", json!([])), &Echo::default()).await,
                        &json!(n),
                    )?;
                }
                starts(&*service, 1)
            })
        },
    }
}

/// A call over its host calls takes the service down; the next starts it
/// again, cold.
pub fn a_stop_starts_the_service_again_cold() -> ServiceCase {
    ServiceCase {
        name: "a_stop_starts_the_service_again_cold",
        run: |sandbox| {
            Box::pin(async move {
                let service = sandbox.serve(spec(vec![module("a", &["db.get"], COUNTER)]));
                let host = Echo::default();
                value(
                    &invoke(&*service, &call("a", "inc", json!([])), &host).await,
                    &json!(1),
                )?;
                let one = Limits {
                    max_calls: 1,
                    ..Limits::default()
                };
                let out = service
                    .invoke(
                        &call("a", "spend", json!([])),
                        &host,
                        &one,
                        &CancelToken::new(),
                    )
                    .await;
                error(&out, ErrorKind::CallLimit, "")?;
                value(
                    &invoke(&*service, &call("a", "inc", json!([])), &host).await,
                    &json!(1),
                )?;
                starts(&*service, 2)
            })
        },
    }
}

/// A call that throws ends alone; one whose body never settles ends with
/// that; the service stays up.
pub fn a_thrown_call_leaves_the_service_up() -> ServiceCase {
    ServiceCase {
        name: "a_thrown_call_leaves_the_service_up",
        run: |sandbox| {
            Box::pin(async move {
                let source = "let n = 0;\nasync function inc() { return ++n; }\nasync function fail() {\n  throw new RangeError(\"no\");\n}\nasync function hang() { await new Promise(() => {}); }\nexport default { __proto__: null, inc, fail, hang };\n";
                let service = sandbox.serve(spec(vec![module("a", &[], source)]));
                let host = Echo::default();
                value(
                    &invoke(&*service, &call("a", "inc", json!([])), &host).await,
                    &json!(1),
                )?;
                let out = invoke(&*service, &call("a", "fail", json!([])), &host).await;
                error(&out, ErrorKind::Thrown, "RangeError: no (line 4)")?;
                let out = invoke(&*service, &call("a", "hang", json!([])), &host).await;
                error(&out, ErrorKind::Thrown, "never settles")?;
                value(
                    &invoke(&*service, &call("a", "inc", json!([])), &host).await,
                    &json!(2),
                )?;
                starts(&*service, 1)
            })
        },
    }
}

/// Each pack's module has its own `clax`, of its own operations and
/// `clax.error`; its calls reach the host of its invocation.
pub fn each_pack_has_its_own_clax() -> ServiceCase {
    ServiceCase {
        name: "each_pack_has_its_own_clax",
        run: |sandbox| {
            Box::pin(async move {
                let a = "async function probe() {\n  return [typeof clax.db.get, typeof clax.x, typeof clax.error, await clax.db.get(\"c\", 1)];\n}\nexport default { __proto__: null, probe };\n";
                let b = "async function probe() {\n  return [typeof clax.db, typeof clax.x.y, Object.isFrozen(clax)];\n}\nexport default { __proto__: null, probe };\n";
                let service = sandbox.serve(spec(vec![
                    module("a", &["db.get"], a),
                    module("b", &["x.y"], b),
                ]));
                let host = Echo::default();
                value(
                    &invoke(&*service, &call("a", "probe", json!([])), &host).await,
                    &json!(["function", "undefined", "function", {"op": "db.get", "args": ["c", 1]}]),
                )?;
                value(
                    &invoke(&*service, &call("b", "probe", json!([])), &host).await,
                    &json!(["undefined", "function", true]),
                )?;
                let seen = host.seen.lock().unwrap_or_else(|e| e.into_inner()).clone();
                if seen != ["db.get"] {
                    return Err(format!("the host saw {seen:?}"));
                }
                // No module gets another pack's `clax` without its token,
                // and none can replace the global that gives it.
                let c = "async function steal() {\n  let got;\n  try { __claxPack(\"a\", \"guess\"); got = \"given\"; } catch (e) { got = e.name; }\n  const d = Object.getOwnPropertyDescriptor(globalThis, \"__claxPack\");\n  return [got, d.writable, d.configurable];\n}\nexport default { __proto__: null, steal };\n";
                let service =
                    sandbox.serve(spec(vec![module("a", &["db.get"], a), module("c", &[], c)]));
                value(
                    &invoke(&*service, &call("c", "steal", json!([])), &host).await,
                    &json!(["TypeError", false, false]),
                )
            })
        },
    }
}

/// A call one library makes of another pack's is answered by the same
/// service while the first waits, each with its own clock and random
/// numbers; a pack entered while one of its operations runs is refused.
pub fn a_dependency_call_is_answered_by_the_same_service() -> ServiceCase {
    ServiceCase {
        name: "a_dependency_call_is_answered_by_the_same_service",
        run: |sandbox| {
            Box::pin(async move {
                let a = "async function g() {\n  const r = Math.random();\n  const v = await clax.b.f(2);\n  return [v, Date.now(), r, Math.random()];\n}\nasync function loop() {\n  try { return await clax.b.back(); } catch (e) { return e.message.includes(\"called while one of its operations runs\"); }\n}\nexport default { __proto__: null, g, loop };\n";
                let b = "async function f(x) {\n  return [x, Date.now(), Math.random()];\n}\nasync function back() { return await clax.a.g(); }\nexport default { __proto__: null, f, back };\n";
                let service = sandbox.serve(spec(vec![
                    module("a", &["b.f", "b.back"], a),
                    module("b", &["a.g"], b),
                ]));
                let host = Nesting::new(
                    &*service,
                    Determinism {
                        now_ms: 20,
                        seed: 2,
                    },
                );
                let outer = Invocation {
                    determinism: Determinism {
                        now_ms: 10,
                        seed: 1,
                    },
                    ..call("a", "g", json!([]))
                };
                let mine = seeded_random(1, 2);
                let theirs = seeded_random(2, 1);
                value(
                    &invoke(&*service, &outer, &host).await,
                    &json!([[2, 20, theirs[0]], 10, mine[0], mine[1]]),
                )?;
                value(
                    &invoke(&*service, &call("a", "loop", json!([])), &host).await,
                    &json!(true),
                )?;
                starts(&*service, 1)
            })
        },
    }
}

/// A call made by code an invocation left behind, once no invocation of
/// its pack is in progress, is refused `script_finished`; code
/// generation from strings is off; each invocation keeps its own logs.
pub fn left_behind_code_reaches_no_host() -> ServiceCase {
    ServiceCase {
        name: "left_behind_code_reaches_no_host",
        run: |sandbox| {
            Box::pin(async move {
                let a = "async function plant() {\n  console.log(\"planting\");\n  globalThis.later = () => clax.db.get(\"c\", 1);\n  return 1;\n}\nexport default { __proto__: null, plant };\n";
                let b = "async function pick() {\n  console.log(\"picking\");\n  let evaluated;\n  try { eval(\"1\"); evaluated = true; } catch (e) { evaluated = e.name; }\n  try { await globalThis.later(); return [\"reached\", evaluated]; } catch (e) { return [e.code, evaluated]; }\n}\nexport default { __proto__: null, pick };\n";
                let service =
                    sandbox.serve(spec(vec![module("a", &["db.get"], a), module("b", &[], b)]));
                let host = Echo::default();
                let planted = invoke(&*service, &call("a", "plant", json!([])), &host).await;
                value(&planted, &json!(1))?;
                let picked = invoke(&*service, &call("b", "pick", json!([])), &host).await;
                value(&picked, &json!(["script_finished", "EvalError"]))?;
                if planted.logs != ["planting"] || picked.logs != ["picking"] {
                    return Err(format!("logs {:?} and {:?}", planted.logs, picked.logs));
                }
                let seen = host.seen.lock().unwrap_or_else(|e| e.into_inner()).len();
                if seen != 0 {
                    return Err(format!("the host saw {seen} calls"));
                }
                Ok(())
            })
        },
    }
}

/// A module that does not compile (an early error the validator leaves
/// to the engine, Pack API reference 8.3) ends its calls with its
/// `SyntaxError`: [`ErrorKind::Thrown`] where the engine compiles each
/// module when it is first imported (QuickJS, whose other modules are
/// still served), [`ErrorKind::Syntax`] where it compiles every module
/// as it loads the service (the Worker, where no call of the service is
/// then served). Either settles a library call `provider_error`.
pub fn a_module_that_does_not_compile_fails_its_calls() -> ServiceCase {
    ServiceCase {
        name: "a_module_that_does_not_compile_fails_its_calls",
        run: |sandbox| {
            Box::pin(async move {
                let service = sandbox.serve(spec(vec![
                    module("a", &[], "async function f() {\n  return (;\n}\nexport default { __proto__: null, f };\n"),
                    module("b", &["db.get"], COUNTER),
                ]));
                let host = Echo::default();
                let out = invoke(&*service, &call("a", "f", json!([])), &host).await;
                error(&out, ErrorKind::Thrown, "SyntaxError")
                    .or_else(|_| error(&out, ErrorKind::Syntax, "SyntaxError"))
            })
        },
    }
}

/// A host that answers every call as [`Echo`] does, first cancelling
/// `token` when it has one; with `hold`, it never answers.
struct Cancelling {
    token: Option<CancelToken>,
    hold: bool,
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl Host for Cancelling {
    async fn call(&self, op: &str, args: Value) -> Result<Value, HostError> {
        if let Some(token) = &self.token {
            token.cancel();
        }
        if self.hold {
            std::future::pending::<()>().await;
        }
        Ok(json!({"op": op, "args": args}))
    }
}

/// A library busy between host calls, a turn at a time: past a CPU budget
/// of tens of milliseconds within its first turns, and past a watchdog's
/// half-second floor within its hundred, while each turn yields to the
/// host (so workerd, which enforces no CPU limit, runs on).
const SPINNER: &str = "async function spin() {\n  for (let i = 0; i < 100; i++) { let n = 0; while (n < 3e7) n++; await clax.db.get(i); }\n  return \"escaped\";\n}\nasync function inc() { return 1; }\nexport default { __proto__: null, spin, inc };\n";

/// The limits the CPU cases give their busy invocation: 50 ms of CPU, a
/// budget whose watchdog deadline is the default watchdog's floor.
fn small_cpu() -> Limits {
    Limits {
        cpu_ms: 50,
        ..Limits::default()
    }
}

/// That the service is up again: a call of `pack`'s `inc` answers 1 and
/// the service has started `want` times.
async fn up_again(service: &dyn Service, pack: &str, want: u32) -> Result<(), String> {
    value(
        &invoke(service, &call(pack, "inc", json!([])), &Echo::default()).await,
        &json!(1),
    )?;
    starts(service, want)
}

/// A dependency busy past its CPU (stopped by the engine's own check, or
/// by a watchdog where the engine enforces none) takes the service down
/// under its caller: the outer invocation in progress ends with the
/// inner's [`ErrorKind::CpuLimit`], and the next call starts the service
/// again.
pub fn a_nested_cpu_stop_ends_its_caller() -> ServiceCase {
    ServiceCase {
        name: "a_nested_cpu_stop_ends_its_caller",
        run: |sandbox| {
            Box::pin(async move {
                let a = "async function g() { return await clax.b.spin(); }\nasync function inc() { return 1; }\nexport default { __proto__: null, g, inc };\n";
                let service = sandbox.serve(spec(vec![
                    module("a", &["b.spin"], a),
                    module("b", &["db.get"], SPINNER),
                ]));
                let host = Nesting {
                    limits: small_cpu(),
                    ..Nesting::new(&*service, Determinism { now_ms: 0, seed: 0 })
                };
                let out = invoke(&*service, &call("a", "g", json!([])), &host).await;
                error(&out, ErrorKind::CpuLimit, "50 ms")?;
                starts(&*service, 1)?;
                up_again(&*service, "a", 2).await
            })
        },
    }
}

/// An invocation is held to its service's CPU budget
/// ([`ServiceSpec::limits`]) though its own limits give it more.
pub fn an_invocation_gets_no_more_cpu_than_its_service() -> ServiceCase {
    ServiceCase {
        name: "an_invocation_gets_no_more_cpu_than_its_service",
        run: |sandbox| {
            Box::pin(async move {
                let service = sandbox.serve(ServiceSpec {
                    modules: vec![module("b", &["db.get"], SPINNER)],
                    limits: small_cpu(),
                });
                let out = invoke(&*service, &call("b", "spin", json!([])), &Echo::default()).await;
                error(&out, ErrorKind::CpuLimit, "50 ms")?;
                up_again(&*service, "b", 2).await
            })
        },
    }
}

/// A cancel while a dependency waits on its host ends the invocations in
/// progress [`ErrorKind::Cancelled`] and takes the service down.
pub fn a_cancel_while_waiting_on_the_host_ends_the_stack() -> ServiceCase {
    ServiceCase {
        name: "a_cancel_while_waiting_on_the_host_ends_the_stack",
        run: |sandbox| {
            Box::pin(async move {
                let a = "async function g() { return await clax.b.hold(); }\nasync function inc() { return 1; }\nexport default { __proto__: null, g, inc };\n";
                let b = "async function hold() { await clax.db.get(1); return \"escaped\"; }\nexport default { __proto__: null, hold };\n";
                let service = sandbox.serve(spec(vec![
                    module("a", &["b.hold"], a),
                    module("b", &["db.get"], b),
                ]));
                let token = CancelToken::new();
                // b's host call cancels the run and is never answered.
                let host = Nesting {
                    cancel: token.clone(),
                    hold: Some(token.clone()),
                    ..Nesting::new(&*service, Determinism { now_ms: 0, seed: 0 })
                };
                let out = service
                    .invoke(
                        &call("a", "g", json!([])),
                        &host,
                        &Limits::default(),
                        &token,
                    )
                    .await;
                error(&out, ErrorKind::Cancelled, "")?;
                up_again(&*service, "a", 2).await
            })
        },
    }
}

/// A cancel that lands while the invocation waits on the engine (its host
/// call answered, its library busy) ends it [`ErrorKind::Cancelled`] and
/// takes the service down.
pub fn a_cancel_while_waiting_on_the_engine_takes_the_service_down() -> ServiceCase {
    ServiceCase {
        name: "a_cancel_while_waiting_on_the_engine_takes_the_service_down",
        run: |sandbox| {
            Box::pin(async move {
                let b = "async function work() {\n  await clax.db.get(1);\n  let n = 0; while (n < 1e6) n++;\n  await clax.db.get(2);\n  return \"escaped\";\n}\nasync function inc() { return 1; }\nexport default { __proto__: null, work, inc };\n";
                let service = sandbox.serve(spec(vec![module("b", &["db.get"], b)]));
                let token = CancelToken::new();
                let host = Cancelling {
                    token: Some(token.clone()),
                    hold: false,
                };
                let out = service
                    .invoke(
                        &call("b", "work", json!([])),
                        &host,
                        &Limits::default(),
                        &token,
                    )
                    .await;
                error(&out, ErrorKind::Cancelled, "")?;
                up_again(&*service, "b", 2).await
            })
        },
    }
}

/// An allocation past the service's memory takes it down
/// [`ErrorKind::MemoryLimit`].
pub fn the_memory_limit_takes_the_service_down() -> ServiceCase {
    ServiceCase {
        name: "the_memory_limit_takes_the_service_down",
        run: |sandbox| {
            Box::pin(async move {
                let b = "async function bomb() { const a = []; for (;;) a.push(new Array(10000).fill(a.length)); }\nasync function inc() { return 1; }\nexport default { __proto__: null, bomb, inc };\n";
                let service = sandbox.serve(ServiceSpec {
                    modules: vec![module("b", &[], b)],
                    limits: Limits {
                        memory_bytes: super::MIN_MEMORY_BYTES,
                        ..Limits::default()
                    },
                });
                let out = invoke(&*service, &call("b", "bomb", json!([])), &Echo::default()).await;
                error(&out, ErrorKind::MemoryLimit, "")?;
                up_again(&*service, "b", 2).await
            })
        },
    }
}

/// An invocation dropped before it ended takes its service down: the next
/// call starts the service again.
pub fn a_dropped_invocation_takes_the_service_down() -> ServiceCase {
    ServiceCase {
        name: "a_dropped_invocation_takes_the_service_down",
        run: |sandbox| {
            Box::pin(async move {
                let b = "async function hold() { await clax.db.get(1); return \"escaped\"; }\nasync function inc() { return 1; }\nexport default { __proto__: null, hold, inc };\n";
                let service = sandbox.serve(spec(vec![module("b", &["db.get"], b)]));
                // The host's call cancels `asked` (not the invocation's
                // token) and is never answered; the invocation is dropped
                // once its call is made.
                let asked = CancelToken::new();
                let host = Cancelling {
                    token: Some(asked.clone()),
                    hold: true,
                };
                let (inv, limits, never) = (
                    call("b", "hold", json!([])),
                    Limits::default(),
                    CancelToken::new(),
                );
                if let Some(out) = first(
                    service.invoke(&inv, &host, &limits, &never),
                    asked.cancelled(),
                )
                .await
                {
                    return Err(format!(
                        "the invocation ended: {:?} {:?}",
                        out.value, out.error
                    ));
                }
                up_again(&*service, "b", 2).await
            })
        },
    }
}

/// `Some` of `fut`'s output if it ends first, `None` once `other` does;
/// `fut` is dropped either way.
async fn first<F, G>(fut: F, other: G) -> Option<F::Output>
where
    F: std::future::Future,
    G: std::future::Future<Output = ()>,
{
    let mut fut = std::pin::pin!(fut);
    let mut other = std::pin::pin!(other);
    std::future::poll_fn(|cx| {
        if let std::task::Poll::Ready(v) = fut.as_mut().poll(cx) {
            return std::task::Poll::Ready(Some(v));
        }
        if other.as_mut().poll(cx).is_ready() {
            return std::task::Poll::Ready(None);
        }
        std::task::Poll::Pending
    })
    .await
}

/// Every case.
#[must_use]
pub fn cases() -> Vec<ServiceCase> {
    vec![
        a_module_keeps_its_memory_while_the_service_lives(),
        a_stop_starts_the_service_again_cold(),
        a_thrown_call_leaves_the_service_up(),
        each_pack_has_its_own_clax(),
        a_dependency_call_is_answered_by_the_same_service(),
        left_behind_code_reaches_no_host(),
        a_module_that_does_not_compile_fails_its_calls(),
        a_nested_cpu_stop_ends_its_caller(),
        an_invocation_gets_no_more_cpu_than_its_service(),
        a_cancel_while_waiting_on_the_host_ends_the_stack(),
        a_cancel_while_waiting_on_the_engine_takes_the_service_down(),
        the_memory_limit_takes_the_service_down(),
        a_dropped_invocation_takes_the_service_down(),
    ]
}

/// Runs every case on `sandbox`, one at a time: each one's name and its
/// result.
pub async fn run_all(sandbox: &dyn Sandbox) -> Vec<(&'static str, Result<(), String>)> {
    let mut results = Vec::new();
    for case in cases() {
        results.push((case.name, case.check(sandbox).await));
    }
    results
}
