//! The QuickJS library service (`clax_bot_sandbox`'s crate docs, "Library
//! services"): one QuickJS runtime and its one context, on a thread of its
//! own, holding a clax's pack libraries as ES modules and answering their
//! invocations one after another.
//!
//! The engine thread owns the runtime from the service's start to its
//! end. Each invocation is a [`ToEngine::Start`]; its host calls cross to
//! the caller's task as a run's do, one at a time per invocation, and only
//! the innermost invocation in progress sends: one started from inside a
//! host call of another is answered while that one waits for its reply,
//! so the invocations in progress form a stack, and messages from the
//! engine are always about its top. A Rust caller reads them for its own
//! invocation and keeps any other's for its caller ([`Engine::stash`]).
//!
//! An invocation's CPU is the engine's while it is the top of the stack,
//! measured by the sandbox's [`crate::CpuClock`] and held to its own
//! [`Limits::cpu_ms`] by the interrupt handler; the watchdog bounds the
//! time its caller waited on the engine. A stop of the CPU, call or memory
//! limit, a cancel, a watchdog or a caller dropped mid-call takes the
//! service down: the engine ends every invocation in progress with that
//! error and its thread ends; the next invocation starts it again, cold.
//! A module's code runs nowhere while no invocation is in progress: jobs a
//! finished invocation left run during the next one, charged to it.

use crate::{
    CpuMeter, ExitGuard, Interrupt, QuickJs, RunShared, Stop, abandon, eval_options, heap_bytes,
    lock, micros, source_line_in,
};
use clax_bot_sandbox::{
    CODE_CANCELLED, CODE_INVALID_ARGS, CODE_SCRIPT_FINISHED, CallRecord, CancelToken, ErrorKind,
    Host, HostError, HostReply, Invocation, Limits, LogBuffer, SERVICE, ScriptError, ScriptOutcome,
    Service, ServiceSpec, Thrown,
};
use futures_channel::mpsc;
use futures_util::StreamExt;
use rquickjs::{CaughtError, Context, Ctx, Function, Module, Object, Persistent, Runtime, Value};
use serde_json::Value as Json;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{BuildHasher, Hasher};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// [`QuickJs`]'s service over `spec`.
pub(crate) fn serve(sandbox: &QuickJs, spec: ServiceSpec) -> Box<dyn Service> {
    let valid = spec.validate();
    Box::new(QuickJsService {
        sandbox: sandbox.clone(),
        spec: Arc::new(spec),
        valid,
        state: Mutex::new(Svc::default()),
    })
}

struct QuickJsService {
    sandbox: QuickJs,
    spec: Arc<ServiceSpec>,
    valid: Result<(), String>,
    state: Mutex<Svc>,
}

#[derive(Default)]
struct Svc {
    engine: Option<Arc<Engine>>,
    starts: u32,
    next: u32,
}

enum ToEngine {
    Start {
        inv: u32,
        pack: String,
        op: String,
        args: String,
        now_ms: i64,
        seed: u32,
        limits: Limits,
    },
    /// The host's answer to the call `inv` sent last.
    Reply {
        inv: u32,
        result: Result<Json, HostError>,
    },
}

enum FromEngine {
    Call {
        inv: u32,
        op: String,
        args: Json,
        args_bytes: u64,
    },
    Refused(u32, CallRecord),
    Done(u32, Box<ScriptOutcome>),
}

impl FromEngine {
    fn inv(&self) -> u32 {
        match self {
            FromEngine::Call { inv, .. }
            | FromEngine::Refused(inv, _)
            | FromEngine::Done(inv, _) => *inv,
        }
    }
}

/// The caller's side of one start of the engine.
struct Engine {
    to_engine: Mutex<Option<std::sync::mpsc::Sender<ToEngine>>>,
    from_engine: futures_util::lock::Mutex<mpsc::UnboundedReceiver<FromEngine>>,
    /// Messages read for another invocation than the reader's.
    stash: Mutex<HashMap<u32, VecDeque<FromEngine>>>,
    shared: Arc<RunShared>,
    /// Invocations in progress.
    live: Mutex<u32>,
    /// The error that took the service down, once one has.
    down: Mutex<Option<ScriptError>>,
}

impl Engine {
    fn down(&self) -> Option<ScriptError> {
        lock(&self.down).clone()
    }

    /// Takes the service down with `error`: nothing more is sent to the
    /// engine, which ends once it is idle, or at its next poll.
    fn take_down(&self, error: &ScriptError) {
        let mut down = lock(&self.down);
        if down.is_none() {
            *down = Some(error.clone());
        }
        lock(&self.to_engine).take();
    }

    fn send(&self, message: ToEngine) -> bool {
        lock(&self.to_engine)
            .as_ref()
            .is_some_and(|s| s.send(message).is_ok())
    }

    fn stashed(&self, inv: u32) -> Option<FromEngine> {
        lock(&self.stash)
            .get_mut(&inv)
            .and_then(VecDeque::pop_front)
    }
}

/// Whether an invocation that ended with `kind` took the service down.
fn takes_down(kind: ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::CpuLimit | ErrorKind::MemoryLimit | ErrorKind::CallLimit | ErrorKind::Cancelled
    )
}

/// A token no module's text but its own holds (natively: the process's
/// random hash keys).
fn token() -> String {
    let a = std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish();
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(a);
    format!("{a:016x}{:016x}", h.finish())
}

/// Counts an invocation in progress while it lives; dropped before the
/// invocation ended, it takes the service down.
struct Live<'a> {
    engine: &'a Engine,
    sandbox: &'a QuickJs,
    ended: bool,
}

impl Drop for Live<'_> {
    fn drop(&mut self) {
        *lock(&self.engine.live) -= 1;
        if !self.ended {
            self.engine.take_down(&ScriptError::new(
                ErrorKind::Cancelled,
                "the library call was dropped before it ended",
            ));
            abandon(&self.sandbox.pool, &self.engine.shared);
        }
    }
}

enum Event {
    Cancel,
    Watchdog,
    Message(Option<FromEngine>),
}

impl QuickJsService {
    /// The engine to invoke on, started when none runs; with the ID of
    /// the invocation. `Err`: the error the invocation ends with.
    fn engine(&self) -> Result<(Arc<Engine>, u32), ScriptError> {
        let mut st = lock(&self.state);
        let running = st.engine.clone().filter(|e| e.down().is_none());
        let engine = match running {
            Some(e) => e,
            None => {
                // A call made from inside an invocation of a service that
                // went down ends as that one did.
                if let Some(e) = &st.engine
                    && *lock(&e.live) > 0
                {
                    return Err(e.down().unwrap_or_else(|| {
                        ScriptError::new(ErrorKind::Unavailable, "the service is down")
                    }));
                }
                let e = self.start()?;
                st.starts += 1;
                st.engine = Some(e.clone());
                e
            }
        };
        st.next += 1;
        Ok((engine, st.next))
    }

    /// Starts the engine thread.
    fn start(&self) -> Result<Arc<Engine>, ScriptError> {
        {
            let state = lock(&self.sandbox.pool.state);
            if state.live >= self.sandbox.abandon_cap {
                return Err(ScriptError::new(
                    ErrorKind::Unavailable,
                    format!(
                        "the sandbox has {} abandoned scripts still running; try again later",
                        state.live
                    ),
                ));
            }
        }
        let (to_host, from_engine) = mpsc::unbounded::<FromEngine>();
        let (to_engine, from_host) = std::sync::mpsc::channel::<ToEngine>();
        let shared = Arc::new(RunShared {
            cancel: AtomicBool::new(false),
            cpu_us: AtomicU64::new(0),
            peak: AtomicU64::new(0),
            logs: Mutex::new(LogBuffer::new(0)),
            fate: Mutex::new((false, false)),
        });
        let thread = EngineThread {
            spec: self.spec.clone(),
            clock: self.sandbox.clock.clone(),
            shared: shared.clone(),
        };
        let exit = ExitGuard {
            pool: self.sandbox.pool.clone(),
            run: shared.clone(),
        };
        std::thread::Builder::new()
            .name("clax-bot-js-service".into())
            .spawn(move || {
                let _exit = exit;
                thread.run(&to_host, &from_host);
            })
            .map_err(|e| {
                ScriptError::new(
                    ErrorKind::Unavailable,
                    format!("the sandbox could not start a thread: {e}"),
                )
            })?;
        Ok(Arc::new(Engine {
            to_engine: Mutex::new(Some(to_engine)),
            from_engine: futures_util::lock::Mutex::new(from_engine),
            stash: Mutex::new(HashMap::new()),
            shared,
            live: Mutex::new(0),
            down: Mutex::new(None),
        }))
    }
}

#[async_trait::async_trait]
impl Service for QuickJsService {
    async fn invoke(
        &self,
        call: &Invocation,
        host: &dyn Host,
        limits: &Limits,
        cancel: &CancelToken,
    ) -> ScriptOutcome {
        let started = Instant::now();
        if let Err(e) = limits.validate() {
            return ScriptOutcome::failed(ErrorKind::InvalidLimits, e);
        }
        if let Err(e) = &self.valid {
            return ScriptOutcome::failed(
                ErrorKind::InvalidOps,
                format!("the service's libraries are not usable: {e}"),
            );
        }
        if !self.spec.modules.iter().any(|m| m.pack == call.pack) {
            return ScriptOutcome::failed(
                ErrorKind::InvalidOps,
                format!("the service holds no library of the pack {}", call.pack),
            );
        }
        if let Err(e) = QuickJs::self_test() {
            return ScriptOutcome::failed(ErrorKind::Unavailable, e);
        }
        if cancel.is_cancelled() {
            return ScriptOutcome::failed(ErrorKind::Cancelled, "the run was cancelled");
        }
        let (engine, inv) = match self.engine() {
            Ok(e) => e,
            Err(error) => {
                return ScriptOutcome {
                    error: Some(error),
                    ..ScriptOutcome::default()
                };
            }
        };
        *lock(&engine.live) += 1;
        let mut live = Live {
            engine: &engine,
            sandbox: &self.sandbox,
            ended: false,
        };
        let sent = engine.send(ToEngine::Start {
            inv,
            pack: call.pack.clone(),
            op: call.op.clone(),
            args: call.args.to_string(),
            now_ms: call.determinism.now_ms,
            seed: call.determinism.seed,
            limits: *limits,
        });
        let mut calls = Vec::new();
        let deadline = self.sandbox.watchdog.deadline(limits.cpu_ms);
        let mut busy = Duration::ZERO;
        let stopped = |kind: ErrorKind, message: String, busy: Duration, calls: Vec<CallRecord>| {
            let error = ScriptError::new(kind, message);
            engine.take_down(&error);
            abandon(&self.sandbox.pool, &engine.shared);
            ScriptOutcome {
                value: None,
                logs: Vec::new(),
                calls,
                error: Some(error),
                cpu_us: engine.shared.cpu_us.load(Ordering::SeqCst),
                busy_us: micros(busy),
                mem_peak_bytes: engine.shared.peak.load(Ordering::SeqCst),
                wall_us: micros(started.elapsed()),
            }
        };
        let down = |calls: Vec<CallRecord>| ScriptOutcome {
            calls,
            error: Some(engine.down().unwrap_or_else(|| {
                ScriptError::new(
                    ErrorKind::Thrown,
                    "the service's engine ended without an outcome",
                )
            })),
            mem_peak_bytes: engine.shared.peak.load(Ordering::SeqCst),
            wall_us: micros(started.elapsed()),
            ..ScriptOutcome::default()
        };
        if !sent {
            live.ended = true;
            return down(calls);
        }
        let mut outcome = loop {
            let event = if let Some(m) = engine.stashed(inv) {
                Event::Message(Some(m))
            } else {
                let left = deadline.saturating_sub(busy);
                let waited = tokio::time::Instant::now();
                let mut reader = engine.from_engine.lock().await;
                let event = tokio::select! {
                    biased;
                    () = cancel.cancelled() => Event::Cancel,
                    m = reader.next() => Event::Message(m),
                    () = tokio::time::sleep(left) => Event::Watchdog,
                };
                drop(reader);
                busy += waited.elapsed();
                event
            };
            match event {
                Event::Cancel => {
                    live.ended = true;
                    return stopped(
                        ErrorKind::Cancelled,
                        "the run was cancelled".into(),
                        busy,
                        calls,
                    );
                }
                Event::Watchdog => {
                    live.ended = true;
                    return stopped(
                        ErrorKind::CpuLimit,
                        format!(
                            "the library call used more than its {} ms of CPU time (stopped from outside after {} ms busy)",
                            limits.cpu_ms,
                            busy.as_millis()
                        ),
                        busy,
                        calls,
                    );
                }
                Event::Message(None) => {
                    live.ended = true;
                    return down(calls);
                }
                Event::Message(Some(m)) if m.inv() != inv => {
                    lock(&engine.stash).entry(m.inv()).or_default().push_back(m);
                }
                Event::Message(Some(FromEngine::Refused(_, record))) => calls.push(record),
                Event::Message(Some(FromEngine::Done(_, outcome))) => break *outcome,
                Event::Message(Some(FromEngine::Call {
                    op,
                    args,
                    args_bytes,
                    ..
                })) => {
                    let t = Instant::now();
                    let result = tokio::select! {
                        biased;
                        () = cancel.cancelled() => None,
                        r = host.ask(&op, args) => Some(r),
                    };
                    let us = micros(t.elapsed());
                    let Some(reply) = result else {
                        calls.push(CallRecord {
                            op,
                            ok: false,
                            code: Some(CODE_CANCELLED.into()),
                            args_bytes,
                            us,
                        });
                        live.ended = true;
                        return stopped(
                            ErrorKind::Cancelled,
                            "the run was cancelled".into(),
                            busy,
                            calls,
                        );
                    };
                    // A library's host never waits: a waiting answer is one
                    // it cannot have.
                    let result = match reply {
                        HostReply::Answer(r) => r,
                        HostReply::Waiting => Err(HostError::new(
                            "unavailable",
                            "the host has no answer to this call yet, and a library call never waits",
                        )
                        .retryable()),
                    };
                    calls.push(CallRecord {
                        op,
                        ok: result.is_ok(),
                        code: result.as_ref().err().map(|e| e.code.clone()),
                        args_bytes,
                        us,
                    });
                    // An engine that went down while the host answered
                    // sent this invocation's end, or ended: either is read
                    // next.
                    engine.send(ToEngine::Reply { inv, result });
                }
            }
        };
        live.ended = true;
        if let Some(e) = &outcome.error
            && takes_down(e.kind)
        {
            engine.take_down(e);
            if let Some(first) = engine.down()
                && first.kind != e.kind
                && e.kind == ErrorKind::Cancelled
            {
                outcome.error = Some(first);
            }
        }
        let mut all = calls;
        all.extend(std::mem::take(&mut outcome.calls));
        outcome.calls = all;
        outcome.busy_us = micros(busy);
        outcome.wall_us = micros(started.elapsed());
        outcome
    }

    fn starts(&self) -> u32 {
        lock(&self.state).starts
    }
}

/// A host call an invocation made that has not been sent.
enum Queued {
    Call {
        id: u32,
        op: String,
        args: Json,
        args_bytes: u64,
    },
    Refused(CallRecord),
}

/// One invocation in progress, on the engine thread.
struct Inv {
    pack: String,
    limits: Limits,
    queue: VecDeque<Queued>,
    queued_bytes: u64,
    calls_made: u32,
    next_id: u32,
    /// The ID of the call sent and not yet answered.
    waiting: Option<u32>,
    done: Option<(bool, Option<String>)>,
    logs: LogBuffer,
    /// CPU charged to it, up to the last mark.
    cpu: Duration,
}

/// What the natives share with the engine loop.
#[derive(Default)]
struct Invs {
    map: HashMap<u32, Inv>,
    /// Each pack's `clax` operations.
    ops: HashMap<String, HashSet<String>>,
}

/// The engine's CPU accounting: what the interrupt handler reads.
struct Cpu {
    meter: Box<dyn CpuMeter>,
    /// The meter's reading when the current top's segment began.
    mark: Cell<Duration>,
    /// The top's CPU before its segment, and its limit.
    base: Cell<Duration>,
    budget: Cell<Duration>,
}

impl Cpu {
    fn spent(&self) -> Duration {
        self.base.get() + self.meter.elapsed().saturating_sub(self.mark.get())
    }
}

/// The engine thread's side.
struct EngineThread {
    spec: Arc<ServiceSpec>,
    clock: Arc<dyn crate::CpuClock>,
    shared: Arc<RunShared>,
}

/// What the engine keeps between messages.
struct Api {
    invoke: Persistent<Function<'static>>,
    settle: Persistent<Function<'static>>,
    end: Persistent<Function<'static>>,
}

impl EngineThread {
    fn run(
        self,
        to_host: &mpsc::UnboundedSender<FromEngine>,
        from_host: &std::sync::mpsc::Receiver<ToEngine>,
    ) {
        let interrupt = Rc::new(Interrupt::default());
        let invs = Rc::new(RefCell::new(Invs::default()));
        let cpu = Rc::new(Cpu {
            meter: self.clock.start(),
            mark: Cell::new(Duration::ZERO),
            base: Cell::new(Duration::ZERO),
            // The service's own set-up runs no library code, and is held
            // to no invocation's limit.
            budget: Cell::new(Duration::MAX),
        });
        let tokens: HashMap<String, String> = self
            .spec
            .modules
            .iter()
            .map(|m| (m.pack.clone(), token()))
            .collect();
        let set_up = self.set_up(&interrupt, &invs, &cpu, &tokens);
        let (rt, ctx, api) = match set_up {
            Ok(x) => x,
            Err(error) => {
                // Every invocation ends with why the service could not start.
                while let Ok(m) = from_host.recv() {
                    if let ToEngine::Start { inv, .. } = m {
                        let _ = to_host.unbounded_send(FromEngine::Done(
                            inv,
                            Box::new(ScriptOutcome {
                                error: Some(error.clone()),
                                ..ScriptOutcome::default()
                            }),
                        ));
                    }
                }
                return;
            }
        };
        let mut stack: Vec<u32> = Vec::new();
        let mut peak = 0u64;
        // Moves the CPU since the last mark to the top of the stack.
        let charge = |stack: &[u32], invs: &RefCell<Invs>| {
            let now = cpu.meter.elapsed();
            if let Some(top) = stack.last()
                && let Some(r) = invs.borrow_mut().map.get_mut(top)
            {
                r.cpu += now.saturating_sub(cpu.mark.get());
                self.shared.cpu_us.store(micros(r.cpu), Ordering::SeqCst);
            }
            cpu.mark.set(now);
        };
        // Makes the top of the stack the invocation whose CPU the handler
        // holds to its limit.
        let retop = |stack: &[u32], invs: &RefCell<Invs>| {
            if let Some(top) = stack.last()
                && let Some(r) = invs.borrow().map.get(top)
            {
                cpu.base.set(r.cpu);
                cpu.budget.set(Duration::from_millis(r.limits.cpu_ms));
            }
            cpu.mark.set(cpu.meter.elapsed());
        };
        loop {
            // The jobs queued, until none is left or the top has ended.
            if !stack.is_empty() {
                loop {
                    let top_done = stack
                        .last()
                        .and_then(|t| invs.borrow().map.get(t).map(|r| r.done.is_some()))
                        .unwrap_or(true);
                    if top_done {
                        break;
                    }
                    match rt.execute_pending_job() {
                        Ok(true) => {}
                        Ok(false) => break,
                        Err(job) => {
                            let t = job.0.with(|ctx| {
                                thrown(
                                    CaughtError::from_error(&ctx, rquickjs::Error::Exception),
                                    "",
                                )
                            });
                            let error = self.failure(&ctx, &interrupt, t);
                            if takes_down(error.kind) {
                                charge(&stack, &invs);
                                self.kill(&stack, &invs, &error, peak, to_host);
                                return;
                            }
                        }
                    }
                }
            }
            charge(&stack, &invs);
            peak = peak.max(
                heap_bytes(&rt)
                    .saturating_add(invs.borrow().map.values().map(|r| r.queued_bytes).sum()),
            );
            self.shared.peak.store(peak, Ordering::SeqCst);
            // A stop takes the whole service down.
            let stop = interrupt
                .stop
                .get()
                .map(|s| self.limit_error(s, &stack, &invs));
            let over = stack
                .last()
                .and_then(|t| {
                    invs.borrow()
                        .map
                        .get(t)
                        .map(|r| r.cpu > Duration::from_millis(r.limits.cpu_ms))
                })
                .unwrap_or(false);
            let over = over.then(|| self.limit_error(Stop::Cpu, &stack, &invs));
            let memory =
                (!stack.is_empty() && out_of_memory(&ctx, &interrupt)).then(|| self.memory_error());
            if let Some(error) = stop.or(over).or(memory) {
                self.kill(&stack, &invs, &error, peak, to_host);
                return;
            }
            // The invocations that ended.
            let ended: Vec<u32> = stack
                .iter()
                .copied()
                .filter(|t| invs.borrow().map.get(t).is_some_and(|r| r.done.is_some()))
                .collect();
            if !ended.is_empty() {
                for inv in ended {
                    stack.retain(|t| *t != inv);
                    if let Some(r) = invs.borrow_mut().map.remove(&inv) {
                        let (ok, payload) = r.done.clone().unwrap_or((false, None));
                        let result = if ok {
                            Ok(payload)
                        } else {
                            Err(payload
                                .as_deref()
                                .and_then(|p| serde_json::from_str::<Thrown>(p).ok())
                                .unwrap_or_default()
                                .into_error())
                        };
                        Self::finish(inv, r, result, peak, to_host);
                    }
                }
                retop(&stack, &invs);
            }
            // The top sends its next call, or has nothing left to wait on.
            if let Some(&top) = stack.last() {
                let next = {
                    let mut invs = invs.borrow_mut();
                    let r = invs.map.get_mut(&top);
                    match r {
                        Some(r) if r.waiting.is_none() => {
                            let mut sent = None;
                            while let Some(item) = r.queue.pop_front() {
                                match item {
                                    Queued::Refused(record) => {
                                        let _ = to_host
                                            .unbounded_send(FromEngine::Refused(top, record));
                                    }
                                    Queued::Call {
                                        id,
                                        op,
                                        args,
                                        args_bytes,
                                    } => {
                                        r.queued_bytes -= args_bytes;
                                        r.waiting = Some(id);
                                        sent = Some(FromEngine::Call {
                                            inv: top,
                                            op,
                                            args,
                                            args_bytes,
                                        });
                                        break;
                                    }
                                }
                            }
                            Some(sent)
                        }
                        _ => None,
                    }
                };
                match next {
                    Some(Some(call)) => {
                        if to_host.unbounded_send(call).is_err() {
                            return;
                        }
                    }
                    Some(None) => {
                        stack.pop();
                        let _ = ctx.with(|ctx| -> rquickjs::Result<()> {
                            api.end.clone().restore(&ctx)?.call::<_, ()>((top,))
                        });
                        if let Some(r) = invs.borrow_mut().map.remove(&top) {
                            Self::finish(
                                top,
                                r,
                                Err(ScriptError::new(
                                    ErrorKind::Thrown,
                                    "the library call awaited a promise that never settles",
                                )),
                                peak,
                                to_host,
                            );
                        }
                        retop(&stack, &invs);
                        continue;
                    }
                    None => {}
                }
            }
            let Ok(message) = from_host.recv() else {
                return;
            };
            match message {
                ToEngine::Start {
                    inv,
                    pack,
                    op,
                    args,
                    now_ms,
                    seed,
                    limits,
                } => {
                    charge(&stack, &invs);
                    invs.borrow_mut().map.insert(
                        inv,
                        Inv {
                            pack: pack.clone(),
                            limits,
                            queue: VecDeque::new(),
                            queued_bytes: 0,
                            calls_made: 0,
                            next_id: 0,
                            waiting: None,
                            done: None,
                            logs: LogBuffer::new(limits.max_log_bytes),
                            cpu: Duration::ZERO,
                        },
                    );
                    stack.push(inv);
                    retop(&stack, &invs);
                    let started = ctx.with(|ctx| -> rquickjs::Result<()> {
                        let invoke = api.invoke.clone().restore(&ctx)?;
                        invoke.call::<_, ()>((
                            inv,
                            pack,
                            op,
                            args,
                            now_ms as f64,
                            f64::from(seed),
                            limits.max_call_args_bytes as f64,
                        ))
                    });
                    if started.is_err() {
                        let error = interrupt
                            .stop
                            .get()
                            .map(|s| self.limit_error(s, &stack, &invs))
                            .unwrap_or_else(|| {
                                ScriptError::new(
                                    ErrorKind::Thrown,
                                    "the library call could not start",
                                )
                            });
                        self.kill(&stack, &invs, &error, peak, to_host);
                        return;
                    }
                }
                ToEngine::Reply { inv, result, .. } => {
                    let id = invs
                        .borrow_mut()
                        .map
                        .get_mut(&inv)
                        .and_then(|r| r.waiting.take());
                    let Some(id) = id else { continue };
                    let (ok, json) = match result {
                        Ok(v) => (true, v.to_string()),
                        Err(e) => (false, e.reply_json()),
                    };
                    let settled = ctx.with(|ctx| -> rquickjs::Result<()> {
                        let settle = api.settle.clone().restore(&ctx)?;
                        settle.call::<_, ()>((inv, id, ok, json))
                    });
                    if settled.is_err() {
                        let error = interrupt
                            .stop
                            .get()
                            .map(|s| self.limit_error(s, &stack, &invs))
                            .unwrap_or_else(|| self.memory_error());
                        self.kill(&stack, &invs, &error, peak, to_host);
                        return;
                    }
                }
            }
        }
    }

    /// The runtime, its context and the service's functions, every
    /// pack's `clax` made and the realm locked down; or why not.
    fn set_up(
        &self,
        interrupt: &Rc<Interrupt>,
        invs: &Rc<RefCell<Invs>>,
        cpu: &Rc<Cpu>,
        tokens: &HashMap<String, String>,
    ) -> Result<(Runtime, Context, Api), ScriptError> {
        let unavailable = |what: &str, e: &dyn std::fmt::Display| {
            ScriptError::new(
                ErrorKind::Unavailable,
                format!("the service could not {what}: {e}"),
            )
        };
        let rt = Runtime::new().map_err(|e| unavailable("start QuickJS", &e))?;
        rt.set_memory_limit(usize::try_from(self.spec.limits.memory_bytes).unwrap_or(usize::MAX));
        {
            let interrupt = interrupt.clone();
            let cpu = cpu.clone();
            let shared = self.shared.clone();
            rt.set_interrupt_handler(Some(Box::new(move || {
                if interrupt.probing.get() {
                    interrupt.hit.set(true);
                    return true;
                }
                if interrupt.stop.get().is_some() {
                    return true;
                }
                if shared.cancel.load(Ordering::Relaxed) {
                    interrupt.stop.set(Some(Stop::Cancelled));
                    return true;
                }
                let spent = cpu.spent();
                shared.cpu_us.store(micros(spent), Ordering::Relaxed);
                if spent > cpu.budget.get() {
                    interrupt.stop.set(Some(Stop::Cpu));
                    return true;
                }
                false
            })));
        }
        let ctx = Context::full(&rt).map_err(|e| unavailable("make a context", &e))?;
        {
            let mut invs = invs.borrow_mut();
            for m in &self.spec.modules {
                invs.ops
                    .insert(m.pack.clone(), m.ops.iter().cloned().collect());
            }
        }
        let api = ctx.with(|ctx| -> Result<Api, String> {
            let caught = |e: rquickjs::Error| thrown(CaughtError::from_error(&ctx, e), "").message;
            let natives = self
                .natives(&ctx, interrupt, invs, tokens)
                .map_err(caught)?;
            let service: Function = ctx
                .eval_with_options(SERVICE.as_bytes(), eval_options("clax:service"))
                .map_err(caught)?;
            let packs = Object::new(ctx.clone()).map_err(caught)?;
            for m in &self.spec.modules {
                let pack = Object::new(ctx.clone()).map_err(caught)?;
                pack.set("ops", m.ops.clone()).map_err(caught)?;
                pack.set("token", tokens[&m.pack].as_str())
                    .map_err(caught)?;
                packs.set(m.pack.as_str(), pack).map_err(caught)?;
            }
            let api: Object = service.call((natives, packs)).map_err(caught)?;
            let lockdown: Function = api.get("lockdown").map_err(caught)?;
            lockdown.call::<_, ()>(()).map_err(caught)?;
            let invoke: Function = api.get("invoke").map_err(caught)?;
            let settle: Function = api.get("settle").map_err(caught)?;
            let end: Function = api.get("end").map_err(caught)?;
            Ok(Api {
                invoke: Persistent::save(&ctx, invoke),
                settle: Persistent::save(&ctx, settle),
                end: Persistent::save(&ctx, end),
            })
        });
        let api = api.map_err(|e| unavailable("set up its libraries", &e))?;
        Ok((rt, ctx, api))
    }

    /// The natives the service's JavaScript takes: `call`, `log`, `done`
    /// and `load`.
    fn natives<'js>(
        &self,
        ctx: &Ctx<'js>,
        interrupt: &Rc<Interrupt>,
        invs: &Rc<RefCell<Invs>>,
        tokens: &HashMap<String, String>,
    ) -> rquickjs::Result<Object<'js>> {
        let natives = Object::new(ctx.clone())?;
        let call = {
            let invs = invs.clone();
            let interrupt = interrupt.clone();
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>,
                      inv: u32,
                      op: String,
                      args: Value<'js>|
                      -> rquickjs::Result<u32> {
                    let mut invs = invs.borrow_mut();
                    let Invs { map, ops } = &mut *invs;
                    let Some(r) = map.get_mut(&inv).filter(|r| r.done.is_none()) else {
                        return Err(rquickjs::Exception::throw_type(
                            &ctx,
                            "the library call has finished; this call was not made",
                        ));
                    };
                    if !ops.get(&r.pack).is_some_and(|o| o.contains(&op)) {
                        return Err(rquickjs::Exception::throw_type(
                            &ctx,
                            &format!("no operation {op:?}"),
                        ));
                    }
                    let max_calls = r.limits.max_calls;
                    let max_bytes = r.limits.max_call_args_bytes;
                    if r.calls_made >= max_calls {
                        interrupt.stop.set(Some(Stop::Calls));
                        return Err(rquickjs::Exception::throw_internal(
                            &ctx,
                            &format!("the library call made more than its {max_calls} host calls"),
                        ));
                    }
                    r.calls_made += 1;
                    let text = args.as_string().map(rquickjs::String::to_string);
                    let checked: Result<(Json, u64), (String, u64)> = match text {
                        Some(Ok(text)) => {
                            let bytes = text.len() as u64;
                            if bytes > max_bytes {
                                Err((
                                    format!(
                                        "the arguments of {op} are {bytes} bytes of JSON; the limit is {max_bytes}"
                                    ),
                                    bytes,
                                ))
                            } else {
                                match serde_json::from_str::<Json>(&text) {
                                    Ok(v) if v.is_array() => Ok((v, bytes)),
                                    Ok(_) => Err((
                                        format!(
                                            "the arguments of {op} do not serialise as an array"
                                        ),
                                        bytes,
                                    )),
                                    Err(e) => Err((
                                        format!(
                                            "the arguments of {op} do not parse back from their JSON: {e}"
                                        ),
                                        bytes,
                                    )),
                                }
                            }
                        }
                        Some(Err(_)) => {
                            Err((format!("the arguments of {op} are not valid text"), 0))
                        }
                        None => match args.as_number() {
                            Some(n) => Err((
                                format!(
                                    "the arguments of {op} are at least {n} bytes of JSON; the limit is {max_bytes}"
                                ),
                                n as u64,
                            )),
                            None => Err((format!("the arguments of {op} have no JSON"), 0)),
                        },
                    };
                    match checked {
                        Ok((args, args_bytes)) => {
                            let id = r.next_id;
                            r.next_id += 1;
                            r.queued_bytes += args_bytes;
                            r.queue.push_back(Queued::Call {
                                id,
                                op,
                                args,
                                args_bytes,
                            });
                            Ok(id)
                        }
                        Err((message, args_bytes)) => {
                            r.queue.push_back(Queued::Refused(CallRecord {
                                op,
                                ok: false,
                                code: Some(CODE_INVALID_ARGS.into()),
                                args_bytes,
                                us: 0,
                            }));
                            Err(rquickjs::Exception::throw_type(&ctx, &message))
                        }
                    }
                },
            )?
        };
        let log = {
            let invs = invs.clone();
            Function::new(ctx.clone(), move |inv: u32, line: Value<'js>| {
                let line = line
                    .as_string()
                    .and_then(|s| s.to_string().ok())
                    .unwrap_or_else(|| "[unprintable]".into());
                if let Some(r) = invs.borrow_mut().map.get_mut(&inv) {
                    r.logs.push(line);
                }
            })?
        };
        let done = {
            let invs = invs.clone();
            Function::new(
                ctx.clone(),
                move |inv: u32, ok: bool, payload: Option<String>| {
                    if let Some(r) = invs.borrow_mut().map.get_mut(&inv)
                        && r.done.is_none()
                    {
                        r.done = Some((ok, payload));
                    }
                },
            )?
        };
        let load = {
            let texts: HashMap<String, String> = self
                .spec
                .modules
                .iter()
                .map(|m| (m.pack.clone(), m.text(&tokens[&m.pack])))
                .collect();
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, pack: String| -> rquickjs::Result<Object<'js>> {
                    let Some(text) = texts.get(&pack) else {
                        return Err(rquickjs::Exception::throw_type(
                            &ctx,
                            &format!("no library of the pack {pack}"),
                        ));
                    };
                    let declared =
                        Module::declare(ctx.clone(), format!("packs/{pack}/lib.js"), text.clone())?;
                    let (module, done) = declared.eval()?;
                    let out = Object::new(ctx.clone())?;
                    out.set("done", done)?;
                    out.set("namespace", module.namespace()?)?;
                    Ok(out)
                },
            )?
        };
        natives.set("call", call)?;
        natives.set("log", log)?;
        natives.set("done", done)?;
        natives.set("load", load)?;
        Ok(natives)
    }

    fn limit_error(&self, stop: Stop, stack: &[u32], invs: &RefCell<Invs>) -> ScriptError {
        let invs = invs.borrow();
        let top = stack.last().and_then(|t| invs.map.get(t));
        let cpu_ms = top.map_or(self.spec.limits.cpu_ms, |r| r.limits.cpu_ms);
        let max_calls = top.map_or(self.spec.limits.max_calls, |r| r.limits.max_calls);
        match stop {
            Stop::Cpu => ScriptError::new(
                ErrorKind::CpuLimit,
                format!("the library call used more than its {cpu_ms} ms of CPU time"),
            ),
            Stop::Calls => ScriptError::new(
                ErrorKind::CallLimit,
                format!("the library call made more than its {max_calls} host calls"),
            ),
            Stop::Cancelled => ScriptError::new(ErrorKind::Cancelled, "the run was cancelled"),
        }
    }

    fn memory_error(&self) -> ScriptError {
        ScriptError::new(
            ErrorKind::MemoryLimit,
            format!(
                "the libraries needed more than their service's {} bytes of memory",
                self.spec.limits.memory_bytes
            ),
        )
    }

    /// The error an exception that escaped a job ends with: a stop the
    /// engine made, else running out of memory, else what was thrown.
    fn failure(&self, ctx: &Context, interrupt: &Interrupt, t: Thrown) -> ScriptError {
        if let Some(stop) = interrupt.stop.get() {
            return match stop {
                Stop::Cpu => {
                    ScriptError::new(ErrorKind::CpuLimit, "the library call ran out of CPU")
                }
                Stop::Calls => ScriptError::new(
                    ErrorKind::CallLimit,
                    "the library call made too many host calls",
                ),
                Stop::Cancelled => ScriptError::new(ErrorKind::Cancelled, "the run was cancelled"),
            };
        }
        if out_of_memory(ctx, interrupt) {
            return self.memory_error();
        }
        t.into_error()
    }

    /// Ends every invocation in progress with `error`: the service is
    /// down.
    fn kill(
        &self,
        stack: &[u32],
        invs: &RefCell<Invs>,
        error: &ScriptError,
        peak: u64,
        to_host: &mpsc::UnboundedSender<FromEngine>,
    ) {
        for inv in stack.iter().rev() {
            if let Some(r) = invs.borrow_mut().map.remove(inv) {
                Self::finish(*inv, r, Err(error.clone()), peak, to_host);
            }
        }
    }

    /// Sends `inv`'s calls left queued (never sent) and its outcome.
    fn finish(
        inv: u32,
        r: Inv,
        ended: Result<Option<String>, ScriptError>,
        peak: u64,
        to_host: &mpsc::UnboundedSender<FromEngine>,
    ) {
        for queued in r.queue {
            let record = match queued {
                Queued::Call { op, args_bytes, .. } => CallRecord {
                    op,
                    ok: false,
                    code: Some(CODE_SCRIPT_FINISHED.into()),
                    args_bytes,
                    us: 0,
                },
                Queued::Refused(record) => record,
            };
            let _ = to_host.unbounded_send(FromEngine::Refused(inv, record));
        }
        let limits = r.limits;
        let ended = ended.and_then(|value| match value {
            Some(json) if json.len() as u64 > limits.max_result_bytes => Err(ScriptError::new(
                ErrorKind::ResultTooLarge,
                format!(
                    "the returned value is {} bytes of JSON; the limit is {} bytes",
                    json.len(),
                    limits.max_result_bytes
                ),
            )),
            Some(json) => serde_json::from_str(&json).map(Some).map_err(|e| {
                ScriptError::new(
                    ErrorKind::Thrown,
                    format!("the returned value does not parse back from its JSON: {e}"),
                )
            }),
            None => Ok(None),
        });
        let (value, error) = match ended {
            Ok(value) => (value, None),
            Err(e) => (None, Some(e)),
        };
        let _ = to_host.unbounded_send(FromEngine::Done(
            inv,
            Box::new(ScriptOutcome {
                value,
                logs: r.logs.into_lines(),
                calls: Vec::new(),
                error,
                cpu_us: micros(r.cpu),
                busy_us: 0,
                mem_peak_bytes: peak,
                wall_us: 0,
            }),
        ));
    }
}

/// Whether an allocation has failed in this runtime (see the run's probe
/// in `lib.rs`).
fn out_of_memory(ctx: &Context, interrupt: &Interrupt) -> bool {
    interrupt.probing.set(true);
    interrupt.hit.set(false);
    ctx.with(|ctx| {
        let _ = ctx.eval::<(), _>("for (;;) {}");
        let _ = ctx.catch();
    });
    interrupt.probing.set(false);
    !interrupt.hit.get()
}

/// A caught exception, described as the service's JavaScript would: its
/// line is the module's own.
fn thrown(err: CaughtError<'_>, file: &str) -> Thrown {
    match err {
        CaughtError::Exception(e) => Thrown {
            name: e
                .as_object()
                .get::<_, Option<String>>("name")
                .ok()
                .flatten()
                .unwrap_or_default(),
            message: e.message().unwrap_or_default(),
            line: if file.is_empty() {
                None
            } else {
                e.stack().and_then(|s| source_line_in(&s, file))
            },
            ..Thrown::default()
        },
        CaughtError::Value(v) => Thrown {
            message: v
                .as_string()
                .and_then(|s| s.to_string().ok())
                .unwrap_or_else(|| format!("{v:?}")),
            ..Thrown::default()
        },
        CaughtError::Error(e) => Thrown {
            message: e.to_string(),
            ..Thrown::default()
        },
    }
}
