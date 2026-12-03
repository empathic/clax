//! The sandbox's test route, wasm32 only, with `CLAX_TEST_ROUTES` = `1`
//! (`test-sandbox.mjs` drives it): the conformance suite of
//! [`clax_bot_sandbox::conformance`] and the Worker's own cases, run on the
//! instance's object against [`LoaderSandbox`] one case per request.
//!
//! - `GET /_worker/sandbox`: every case and every sequence of cases
//!   ([`conformance::sequences`], run as one), and every case of library
//!   services ([`clax_bot_sandbox::service_conformance`]),
//!   `[{name, mode, why}]`: `mode`
//!   `run` (the case must pass as on every sandbox), `differs` (a
//!   documented platform difference, [`PLATFORM_DIFFERENCES`]: the run
//!   must end with the error kind named there) or `platform` (needs a
//!   limit only Cloudflare enforces, [`PLATFORM_ONLY`]: not run under
//!   workerd, where it would hold the runtime);
//! - `POST /_worker/sandbox?case=<name>[&port=<port>]`: runs one case,
//!   `{name, ok, problems, outcome}`. `port` is a listener of the
//!   harness's on 127.0.0.1, which the network probe tries to reach; the
//!   harness checks it was never reached.

use clax_bot_sandbox::conformance::{self, OPS};
use clax_bot_sandbox::{
    CODE_CANCELLED, CancelToken, ErrorKind, Host, HostError, Limits, Sandbox, Script, ScriptOutcome,
};
use serde_json::{Value, json};
use worker::{Env, Response, Result};

use super::budget::{Budget, MAX_IN_FLIGHT};
use super::{LoaderSandbox, PLATFORM_DIFFERENCES, PLATFORM_ONLY};

/// The Worker's own cases, beside the conformance suite's.
const OWN: &[(&str, &str)] = &[
    (
        "worker_without_a_loader_is_unavailable",
        "a sandbox without the LOADER binding ends every run with unavailable",
    ),
    (
        "worker_a_cancel_during_a_host_call_ends_the_run",
        "cancelling while the host answers ends the run as cancelled, with the call's record",
    ),
    (
        "worker_the_watchdog_ends_a_script_busy_between_host_calls",
        "the busy time between host calls counts against the watchdog",
    ),
    (
        "worker_deep_scripts_are_refused_and_the_instance_runs_on",
        "5,000 nested parentheses, 2,000 nested functions and 100,000 `!` each end unavailable, their check run apart from the instance (clax-checker), and the instance runs the next script",
    ),
    (
        "worker_no_network_reaches_a_local_listener",
        "fetch, WebSocket, EventSource, sendBeacon, connect and the Cache API, as globals and from the global's prototypes, all fail",
    ),
    (
        "worker_a_script_and_its_library_service_take_two_isolates",
        "a script's host calls make three library calls on the one service its first starts: two isolates in flight, one service start",
    ),
    (
        "worker_scripts_past_the_budget_wait_and_every_service_loads",
        "six scripts, each with its service, on a budget of ten: five run at once, one waits its turn, and every service loads",
    ),
    (
        "worker_a_service_of_a_script_that_reserved_none_is_unavailable",
        "a script that reserved no room for a library service has its first library call end unavailable",
    ),
    (
        "worker_a_run_cancelled_while_it_waits_for_room_loads_nothing",
        "a run waiting for room in the budget ends cancelled when cancelled, and the room it would have taken is never reserved",
    ),
];

/// A step's script's host: each `echo` is a library call, invoked on the
/// one service the first starts (as a run's step does), answered with
/// what it returned; the service is closed when the script ends.
struct Serving<'a> {
    sandbox: &'a LoaderSandbox,
    service: std::cell::RefCell<Option<Box<dyn clax_bot_sandbox::Service>>>,
    cancel: &'a CancelToken,
}

/// The library each [`Serving`] service holds: a counter.
const COUNTER: &str =
    "let n = 0;\nasync function inc() { return ++n; }\nexport default { __proto__: null, inc };\n";

/// A script that makes three library calls and returns the last answer.
const THREE_CALLS: &str = "await clax.echo(); await clax.echo(); return await clax.echo()";

impl<'a> Serving<'a> {
    fn new(sandbox: &'a LoaderSandbox, cancel: &'a CancelToken) -> Serving<'a> {
        Serving {
            sandbox,
            service: std::cell::RefCell::new(None),
            cancel,
        }
    }

    /// Runs a script of `title` that may start a service when `serves`,
    /// then closes the service; its outcome and the service's starts.
    /// Each title is a person of its own, so scripts of several titles
    /// are bounded by the budget alone, never by one person's share.
    async fn script(&self, title: String, serves: bool) -> (ScriptOutcome, u32) {
        let script = Script::new(title.clone(), THREE_CALLS).for_person(title);
        let script = if serves {
            script.with_service()
        } else {
            script
        };
        let outcome = self
            .sandbox
            .run(&script, self, &Limits::default(), self.cancel)
            .await;
        let starts = self.service.borrow_mut().take().map_or(0, |s| s.starts());
        (outcome, starts)
    }
}

#[async_trait::async_trait(?Send)]
impl Host for Serving<'_> {
    async fn call(&self, _op: &str, _args: Value) -> std::result::Result<Value, HostError> {
        if self.service.borrow().is_none() {
            let spec = clax_bot_sandbox::ServiceSpec {
                modules: vec![clax_bot_sandbox::ServiceModule {
                    pack: "a".into(),
                    source: COUNTER.into(),
                    ops: Vec::new(),
                }],
                limits: Limits::default(),
            };
            *self.service.borrow_mut() = Some(self.sandbox.serve(spec));
        }
        let call = clax_bot_sandbox::Invocation {
            pack: "a".into(),
            op: "inc".into(),
            args: json!([]),
            determinism: clax_bot_sandbox::Determinism { now_ms: 0, seed: 0 },
        };
        // The service is not borrowed across the invocation's await.
        let service = self.service.borrow_mut().take();
        let Some(service) = service else {
            return Err(HostError::new("nested", "no service"));
        };
        let outcome = service
            .invoke(&call, &Echo, &Limits::default(), self.cancel)
            .await;
        *self.service.borrow_mut() = Some(service);
        match (outcome.value, outcome.error) {
            (Some(v), None) => Ok(v),
            (_, e) => Err(HostError::new(
                "nested",
                format!("the library call ended: {e:?}"),
            )),
        }
    }
}

/// Cancels a token on its first call, then answers it.
struct CancelOther(CancelToken);

#[async_trait::async_trait(?Send)]
impl Host for CancelOther {
    async fn call(&self, _op: &str, args: Value) -> std::result::Result<Value, HostError> {
        self.0.cancel();
        Ok(args)
    }
}

/// The network probe: each way out a Worker has, as a global and as the
/// runtime's own on the global object's prototypes; what each did.
const NETWORK_PROBE: &str = r#"const url = "http://127.0.0.1:PORT/probe";
const ws = "ws://127.0.0.1:PORT/probe";
const protos = [];
for (let p = Object.getPrototypeOf(globalThis); p !== null; p = Object.getPrototypeOf(p)) protos.push(p);
const pick = (name) => {
  for (const p of protos) {
    const d = Object.getOwnPropertyDescriptor(p, name);
    if (d) return d.get ? d.get.call(globalThis) : d.value;
  }
  return undefined;
};
const tries = [
  ["fetch", () => fetch(url)],
  ["fetch_from_prototype", () => pick("fetch").call(globalThis, url)],
  ["request_fetch", () => pick("fetch").call(globalThis, new Request(url, { method: "POST", body: "x" }))],
  ["websocket", () => new WebSocket(ws)],
  ["websocket_from_prototype", () => new (pick("WebSocket"))(ws)],
  ["websocket_upgrade_fetch", () => pick("fetch").call(globalThis, url, { headers: { upgrade: "websocket" } })],
  ["eventsource", () => new EventSource(url)],
  ["eventsource_from_prototype", () => new (pick("EventSource"))(url)],
  ["send_beacon", () => navigator.sendBeacon(url, "x")],
  ["connect", () => connect("127.0.0.1:PORT")],
  ["connect_from_prototype", () => pick("connect")("127.0.0.1:PORT")],
  ["cache", () => caches.default.match(url)],
  ["cache_from_prototype", () => pick("caches").default.match(url)],
];
const out = {};
for (const [name, attempt] of tries) {
  try {
    const r = await attempt();
    out[name] = r === undefined || r === false ? "nothing" : "made " + Object.prototype.toString.call(r);
  } catch (e) {
    out[name] = "failed " + e.name;
  }
}
return out"#;

fn mode(name: &str) -> (&'static str, &'static str) {
    if let Some((_, why)) = PLATFORM_ONLY.iter().find(|(n, _)| *n == name) {
        return ("platform", why);
    }
    if let Some((_, _, why)) = PLATFORM_DIFFERENCES.iter().find(|(n, _, _)| *n == name) {
        return ("differs", why);
    }
    ("run", "")
}

/// The test route's answer for `path` and `case`, or `None` for a path
/// that is not the route's.
pub async fn route(env: &Env, path: &str, method: &str, query: &str) -> Option<Result<Response>> {
    // Case names are identifiers and the port a number: no decoding.
    let param = |key: &str| {
        query
            .split('&')
            .find_map(|kv| kv.strip_prefix(key)?.strip_prefix('='))
    };
    let case = param("case");
    let port = param("port").and_then(|p| p.parse::<u16>().ok());
    if path != "/_worker/sandbox" {
        return None;
    }
    if method == "GET" {
        let mut all: Vec<Value> = conformance::cases()
            .iter()
            .map(|c| {
                let (mode, why) = mode(c.name);
                json!({"name": c.name, "mode": mode, "why": why})
            })
            .collect();
        all.extend(
            conformance::sequences()
                .iter()
                .map(|s| json!({"name": s.name, "mode": "run", "why": ""})),
        );
        all.extend(
            clax_bot_sandbox::service_conformance::cases()
                .iter()
                .map(|c| match mode(c.name) {
                    ("run", _) => {
                        json!({"name": c.name, "mode": "run", "why": "a library service"})
                    }
                    (mode, why) => json!({"name": c.name, "mode": mode, "why": why}),
                }),
        );
        all.extend(
            OWN.iter()
                .map(|(name, why)| json!({"name": name, "mode": "run", "why": why})),
        );
        return Some(Response::from_json(&all));
    }
    let Some(name) = case else {
        return Some(Response::error("case is required", 400));
    };
    let sandbox = match LoaderSandbox::from_env(env, OPS.iter().copied()) {
        Ok(s) => s,
        Err(e) => return Some(Response::error(e, 500)),
    };
    let result = match conformance::cases().into_iter().find(|c| c.name == name) {
        Some(case) => match PLATFORM_DIFFERENCES.iter().find(|(n, _, _)| *n == name) {
            Some((_, kind, _)) => {
                let host = conformance::ScriptedHost::new(case.calls.clone());
                let outcome = sandbox
                    .run(&case.script(), &host, &case.limits, &CancelToken::new())
                    .await;
                let got = outcome.error.as_ref().map(|e| e.kind);
                if got == Some(*kind) {
                    Ok(outcome)
                } else {
                    Err((
                        format!("expected the documented {kind:?}, got {:?}", outcome.error),
                        Some(outcome),
                    ))
                }
            }
            None => conformance::check(&sandbox, &case)
                .await
                .map_err(|e| (e, None)),
        },
        None => match conformance::sequences()
            .into_iter()
            .find(|s| s.name == name)
        {
            Some(sequence) => conformance::check_sequence(&sandbox, &sequence)
                .await
                .map(|()| ScriptOutcome::default())
                .map_err(|e| (e, None)),
            None => match clax_bot_sandbox::service_conformance::cases()
                .into_iter()
                .find(|c| c.name == name)
            {
                Some(case) => case
                    .check(&sandbox)
                    .await
                    .map(|()| ScriptOutcome::default())
                    .map_err(|e| (e, None)),
                None => own(env, &sandbox, name, port).await,
            },
        },
    };
    Some(Response::from_json(&match result {
        Ok(outcome) => json!({"name": name, "ok": true, "problems": "", "outcome": outcome}),
        Err((problems, outcome)) => {
            json!({"name": name, "ok": false, "problems": problems, "outcome": outcome})
        }
    }))
}

type Checked = std::result::Result<ScriptOutcome, (String, Option<ScriptOutcome>)>;

fn expect(outcome: ScriptOutcome, ok: bool, what: &str) -> Checked {
    if ok {
        Ok(outcome)
    } else {
        Err((what.to_string(), Some(outcome)))
    }
}

/// Cancels the run's token from inside the host's first call.
struct CancellingHost(CancelToken);

#[async_trait::async_trait(?Send)]
impl Host for CancellingHost {
    async fn call(&self, _op: &str, _args: Value) -> std::result::Result<Value, HostError> {
        self.0.cancel();
        std::future::pending::<()>().await;
        Ok(Value::Null)
    }
}

/// Answers every call with its arguments.
struct Echo;

#[async_trait::async_trait(?Send)]
impl Host for Echo {
    async fn call(&self, _op: &str, args: Value) -> std::result::Result<Value, HostError> {
        Ok(args)
    }
}

async fn own(env: &Env, sandbox: &LoaderSandbox, name: &str, port: Option<u16>) -> Checked {
    let limits = Limits::default();
    match name {
        "worker_without_a_loader_is_unavailable" => {
            let bare =
                LoaderSandbox::with_binding(None, OPS.iter().copied()).map_err(|e| (e, None))?;
            let outcome = bare
                .run(
                    &Script::new(name, "return 1"),
                    &Echo,
                    &limits,
                    &CancelToken::new(),
                )
                .await;
            let kind = outcome.error.as_ref().map(|e| e.kind);
            expect(
                outcome,
                kind == Some(ErrorKind::Unavailable),
                "expected unavailable",
            )
        }
        "worker_deep_scripts_are_refused_and_the_instance_runs_on" => {
            // Each would overflow a stack of the module that parses it: the
            // checker's, never this one's. Had this module trapped, this
            // request would have ended with it, before the last script.
            let deep = [
                format!("return {}1{}", "(".repeat(5_000), ")".repeat(5_000)),
                format!(
                    "return {}1{}",
                    "(function(){return ".repeat(2_000),
                    "})".repeat(2_000)
                ),
                format!("return {}1", "!".repeat(100_000)),
            ];
            for code in deep {
                let outcome = sandbox
                    .run(
                        &Script::new(name, code),
                        &Echo,
                        &limits,
                        &CancelToken::new(),
                    )
                    .await;
                let refused = outcome.error.as_ref().is_some_and(|e| {
                    e.kind == ErrorKind::Unavailable && e.message.contains("could not be checked")
                });
                if !refused {
                    return Err(("expected unavailable: not checked".into(), Some(outcome)));
                }
            }
            let next = sandbox
                .run(
                    &Script::new(name, "return 1"),
                    &Echo,
                    &limits,
                    &CancelToken::new(),
                )
                .await;
            let ran = next.error.is_none() && next.value == Some(json!(1));
            expect(next, ran, "expected the next script to return 1")
        }
        "worker_a_cancel_during_a_host_call_ends_the_run" => {
            let cancel = CancelToken::new();
            let outcome = sandbox
                .run(
                    &Script::new(
                        name,
                        r#"console.log("before"); await clax.echo(1); return 2"#,
                    ),
                    &CancellingHost(cancel.clone()),
                    &limits,
                    &cancel,
                )
                .await;
            let ok = outcome.error.as_ref().map(|e| e.kind) == Some(ErrorKind::Cancelled)
                && outcome.logs == ["before"]
                && outcome.calls.len() == 1
                && outcome.calls[0].code.as_deref() == Some(CODE_CANCELLED);
            expect(
                outcome,
                ok,
                "expected cancelled, the log line and the call's record",
            )
        }
        "worker_the_watchdog_ends_a_script_busy_between_host_calls" => {
            // Each turn is busy past its share of the watchdog's 500 ms
            // floor (cpu_ms 50 × 4 is under it) before it calls the host.
            let limits = Limits {
                cpu_ms: 50,
                ..Limits::default()
            };
            let code = "for (let i = 0; i < 100; i++) { let n = 0; while (n < 3e7) n++; await clax.echo(i) } return 'escaped'";
            let outcome = sandbox
                .run(
                    &Script::new(name, code),
                    &Echo,
                    &limits,
                    &CancelToken::new(),
                )
                .await;
            let kind = outcome.error.as_ref().map(|e| e.kind);
            let busy = outcome.busy_us;
            expect(
                outcome,
                kind == Some(ErrorKind::CpuLimit) && busy >= 500_000,
                "expected the watchdog's cpu_limit after at least 500 ms busy",
            )
        }
        "worker_no_network_reaches_a_local_listener" => {
            let Some(port) = port else {
                return Err(("the probe needs the harness's port".into(), None));
            };
            let code = NETWORK_PROBE.replace("PORT", &port.to_string());
            let outcome = sandbox
                .run(
                    &Script::new(name, code),
                    &Echo,
                    &limits,
                    &CancelToken::new(),
                )
                .await;
            let made: Vec<String> = match &outcome.value {
                Some(Value::Object(tries)) => tries
                    .iter()
                    .filter(|(_, v)| {
                        !v.as_str()
                            .is_some_and(|v| v.starts_with("failed") || v == "nothing")
                    })
                    .map(|(k, v)| format!("{k}: {v}"))
                    .collect(),
                _ => vec!["no answer".into()],
            };
            let ok = outcome.error.is_none() && made.is_empty();
            expect(outcome, ok, &format!("a way out did not fail: {made:?}"))
        }
        "worker_a_script_and_its_library_service_take_two_isolates" => {
            let budget = Budget::new(MAX_IN_FLIGHT);
            let sandbox = sandbox_on(env, &budget)?;
            let cancel = CancelToken::new();
            let host = Serving::new(&sandbox, &cancel);
            let (outcome, starts) = host.script(name.to_string(), true).await;
            let usage = budget.usage();
            let ok = outcome.error.is_none()
                && outcome.value == Some(json!(3))
                && starts == 1
                && usage.peak_in_flight == 2
                && usage.peak_reserved == 2
                && (usage.reserved, usage.in_flight) == (0, 0);
            let what = format!(
                "expected 3 from three calls on one service started once, two isolates in flight at most; starts {starts}, usage {usage:?}"
            );
            expect(outcome, ok, &what)
        }
        "worker_scripts_past_the_budget_wait_and_every_service_loads" => {
            let budget = Budget::new(MAX_IN_FLIGHT);
            let sandbox = sandbox_on(env, &budget)?;
            let cancel = CancelToken::new();
            let hosts: Vec<Serving<'_>> = (0..6).map(|_| Serving::new(&sandbox, &cancel)).collect();
            let outcomes = futures_util::future::join_all(
                hosts
                    .iter()
                    .enumerate()
                    .map(|(i, h)| h.script(format!("script {i}"), true)),
            )
            .await;
            let usage = budget.usage();
            let values: Vec<_> = outcomes
                .iter()
                .map(|(o, starts)| (o.value.clone(), o.error.as_ref().map(|e| e.kind), *starts))
                .collect();
            let ok = values.iter().all(|v| *v == (Some(json!(3)), None, 1))
                && usage.waited == 1
                && usage.peak_reserved == MAX_IN_FLIGHT
                && usage.peak_in_flight <= MAX_IN_FLIGHT
                && (usage.reserved, usage.in_flight, usage.waiting) == (0, 0, 0);
            let what = format!(
                "expected six scripts of 3 each, one of them after waiting; got {values:?}, usage {usage:?}"
            );
            expect(ScriptOutcome::default(), ok, &what)
        }
        "worker_a_service_of_a_script_that_reserved_none_is_unavailable" => {
            let budget = Budget::new(MAX_IN_FLIGHT);
            let sandbox = sandbox_on(env, &budget)?;
            let cancel = CancelToken::new();
            let host = Serving::new(&sandbox, &cancel);
            let (outcome, _) = host.script(name.to_string(), false).await;
            let usage = budget.usage();
            let ok = outcome
                .error
                .as_ref()
                .is_some_and(|e| e.message.contains("no room"))
                && usage.peak_in_flight == 1
                && (usage.reserved, usage.in_flight) == (0, 0);
            expect(
                outcome,
                ok,
                &format!(
                    "expected the library call to end unavailable for no room; usage {usage:?}"
                ),
            )
        }
        "worker_a_run_cancelled_while_it_waits_for_room_loads_nothing" => {
            // One slot: the first run holds it while the second waits,
            // and the first run's host call cancels the second.
            let budget = Budget::new(1);
            let sandbox = sandbox_on(env, &budget)?;
            let waiting = CancelToken::new();
            let first = Script::new("first", "return await clax.echo(1)");
            let second = Script::new("second", "return await clax.echo(2)");
            let host = CancelOther(waiting.clone());
            let (a, b) = futures_util::future::join(
                sandbox.run(&first, &host, &limits, &CancelToken::new()),
                sandbox.run(&second, &Echo, &limits, &waiting),
            )
            .await;
            let usage = budget.usage();
            let ok = a.error.is_none()
                && a.value == Some(json!([1]))
                && b.error.as_ref().map(|e| e.kind) == Some(ErrorKind::Cancelled)
                && b.calls.is_empty()
                && b.mem_peak_bytes == 0
                && usage.waited == 1
                && usage.peak_in_flight == 1
                && (usage.reserved, usage.in_flight, usage.waiting) == (0, 0, 0);
            let what = format!(
                "expected the first to return [1] and the second cancelled before it loaded; first {a:?}, usage {usage:?}"
            );
            expect(b, ok, &what)
        }
        _ => Err((format!("no case {name:?}"), None)),
    }
}

/// The case sandbox over the same binding, its runs drawing on `budget`.
fn sandbox_on(
    env: &Env,
    budget: &Budget,
) -> std::result::Result<LoaderSandbox, (String, Option<ScriptOutcome>)> {
    Ok(LoaderSandbox::from_env(env, OPS.iter().copied())
        .map_err(|e| (e, None))?
        .with_budget(budget.clone()))
}
