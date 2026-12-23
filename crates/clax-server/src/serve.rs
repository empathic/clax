//! The daemon process: serving a home, its start record, the idle reaper,
//! the open-file limit, and shutdown. The discovery files clients read are
//! `clax_core::daemon`.

use crate::core::{Core, CoreConfig};
use clax_core::Home;
use clax_core::daemon::DaemonInfo;
use clax_core::daemon::StartingInfo;
use clax_core::daemon::pid_alive;
use clax_core::daemon::port_held;
use clax_core::daemon::port_range;
use clax_core::daemon::read_daemon_info;
use clax_core::daemon::remove_daemon_info;
use clax_core::daemon::write_daemon_info;
use clax_core::daemon::write_starting_info;
use clax_core::daemon::{ServeLock, ServeLockHolder, ServeRole};
use clax_store::{Store, TrimReport};
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{oneshot, watch};

/// How long a stopping core lets the requests it already took finish,
/// after it has told its streams and long polls to end; what is still
/// running then is cut.
pub const DRAIN_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a stopping daemon then waits for the store's queued calls to
/// finish and its threads to stop ([`Core::stop_bounded`]); calls still
/// running are left on their threads, which the process exit ends (the
/// caller must not wait for them: `clax serve` shuts its runtime down in
/// the background as [`serve`] returns), and a write cut short rolls back.
/// A stop signal once shutdown has begun ends the process at once
/// ([`on_signals`]), so the SIGTERM a replacing client sends after 7 s
/// stops the daemon whatever is left; once [`serve`] returns, nothing is
/// left to wait for.
const STORE_STOP_TIMEOUT: Duration = Duration::from_secs(2);
/// How long a starting daemon waits for the home's [`ServeLock`]: a
/// predecessor that is stopping (its drain, then its store's stop) may
/// hold it a few seconds after daemon.json is gone. A daemon still holding
/// it after that is serving the home, and this one exits.
const SERVE_LOCK_WAIT: Duration = Duration::from_secs(10);
/// How long a supervised daemon waits, from asking a holder that is not
/// supervised to stop, for the lock: the holder's drain and store stop.
const EVICT_WAIT: Duration = Duration::from_secs(20);
/// How long a supervised daemon waits for a holder that is not supervised
/// and does not take the shutdown request (or has no daemon.json to take
/// it through yet) before it sends that holder SIGTERM.
const EVICT_SIGTERM_AFTER: Duration = Duration::from_secs(5);
/// How long a holder that took the shutdown request has to stop (its drain
/// and store stop) before it is sent SIGTERM, as a client's replacement
/// gives it.
const EVICT_DRAIN_WAIT: Duration = Duration::from_secs(7);
/// The longest a supervised daemon goes on evicting holders (a client may
/// start another daemon as the last one stops) before it exits.
const EVICT_LIMIT: Duration = Duration::from_secs(60);

/// Publishes this daemon's start in `starting.json` until dropped: the
/// phase and backfill progress it is given, and a heartbeat every second
/// from a thread of its own.
pub struct Starting {
    home: Home,
    info: std::sync::Arc<std::sync::Mutex<StartingInfo>>,
    stop: Option<std::sync::mpsc::Sender<()>>,
    beat: Option<std::thread::JoinHandle<()>>,
    written: Instant,
}

impl Starting {
    /// Writes `starting.json` (phase `opening`) and starts the heartbeat.
    pub fn begin(home: &Home) -> Starting {
        let info = std::sync::Arc::new(std::sync::Mutex::new(StartingInfo {
            pid: std::process::id(),
            phase: "opening".into(),
            done: 0,
            total: 0,
            bytes: 0,
            heartbeat_at: clax_core::time::stamp_now(),
        }));
        let write = |home: &Home, info: &StartingInfo| {
            if let Err(e) = write_starting_info(home, info) {
                tracing::warn!(error = %e, "could not write starting.json");
            }
        };
        write(home, &info.lock().unwrap_or_else(|e| e.into_inner()));
        let (stop, stopped) = std::sync::mpsc::channel::<()>();
        let (h, i) = (home.clone(), info.clone());
        let beat = std::thread::spawn(move || {
            while let Err(std::sync::mpsc::RecvTimeoutError::Timeout) =
                stopped.recv_timeout(Duration::from_secs(1))
            {
                let mut now = i.lock().unwrap_or_else(|e| e.into_inner());
                now.heartbeat_at = clax_core::time::stamp_now();
                write(&h, &now);
            }
        });
        Starting {
            home: home.clone(),
            info,
            stop: Some(stop),
            beat: Some(beat),
            written: Instant::now(),
        }
    }

    /// Records the backfill's progress, writing it at most every 100 ms
    /// within a phase. The copy before a migration and the migrations are
    /// `opening`, as before they reported, so `starting.json` and what the
    /// CLI says of it keep their phases.
    pub fn progress(&mut self, p: &clax_store::backfill::Progress) {
        use clax_store::backfill::Phase;
        let mut info = self.info.lock().unwrap_or_else(|e| e.into_inner());
        let (phase, (done, total, bytes)) = match p.phase {
            Phase::BackingUp | Phase::Migrating => ("opening", (0, 0, 0)),
            other => (other.label(), (p.done, p.total, p.bytes)),
        };
        let changed = info.phase != phase;
        info.phase = phase.to_string();
        (info.done, info.total, info.bytes) = (done, total, bytes);
        if changed || self.written.elapsed() >= Duration::from_millis(100) {
            if let Err(e) = write_starting_info(&self.home, &info) {
                tracing::warn!(error = %e, "could not write starting.json");
            }
            self.written = Instant::now();
        }
    }
}

impl Drop for Starting {
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(b) = self.beat.take() {
            let _ = b.join();
        }
        let _ = std::fs::remove_file(self.home.starting_json());
    }
}

/// One reaper pass: ends the sessions unseen for `idle` whose process is
/// gone ([`Store::reap_sessions`]), hands on the feedback they released,
/// and ends their working records as `system:ttl` (reason `session_end`,
/// naming the agent in `for_actor`).
///
/// # Errors
/// When the store fails.
pub fn reap_idle(
    ctx: &clax_realtime::feedback::FeedbackCtx,
    store: &Store,
    idle: Duration,
    pid_alive: &dyn Fn(u32) -> bool,
) -> clax_core::Result<clax_store::Reaped> {
    let r = store.reap_sessions(idle, pid_alive)?;
    let ttl = clax_core::audit::AuditCtx::system(clax_core::audit::SystemReason::Ttl);
    clax_realtime::feedback::sessions_stop(ctx, store, &ttl, &r.touched, &r.ended);
    Ok(r)
}

/// Whether the machine slept between two reaper passes: wall time `wall`
/// passed while monotonic time (which stands still in sleep) passed only
/// `mono`, more than [`SLEEP_SLACK`] apart.
pub fn slept(wall: Duration, mono: Duration) -> bool {
    wall > mono + SLEEP_SLACK
}

/// How much more wall time than monotonic time between reaper passes
/// counts as the machine having slept.
pub const SLEEP_SLACK: Duration = Duration::from_secs(60);

pub fn generate_token() -> String {
    use rand::RngCore;
    let mut b = [0u8; 32];
    rand::rng().fill_bytes(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The least stack size of a thread of the server's runtime, in bytes.
const WORKER_STACK_SIZE: usize = 8 << 20;

/// The stack size, in bytes, for the threads of a runtime that serves the
/// router: 8 MiB, or `RUST_MIN_STACK` where that is larger.
pub fn worker_stack_size() -> usize {
    stack_size_for(std::env::var("RUST_MIN_STACK").ok().as_deref())
}

/// [`worker_stack_size`] with `RUST_MIN_STACK` set to `min`; one that is
/// not a number counts as unset.
fn stack_size_for(min: Option<&str>) -> usize {
    min.and_then(|v| v.parse().ok())
        .map_or(WORKER_STACK_SIZE, |v: usize| v.max(WORKER_STACK_SIZE))
}

/// Most descriptors the daemon asks for: far more connections than one
/// daemon serves, and a finite limit for the processes it spawns, which
/// inherit it (an unlimited one, which macOS allows, breaks programs that
/// close every descriptor up to the limit).
pub const MAX_OPEN_FILES: u64 = 1 << 20;

/// Raises the soft limit on open descriptors to the hard limit, at most
/// [`MAX_OPEN_FILES`], so one daemon can hold thousands of connections.
/// Where the kernel refuses that, the highest of a few lower steps it
/// accepts is taken. Returns the soft limit before and after.
///
/// # Errors
/// When the limit cannot be read.
pub fn raise_open_file_limit() -> io::Result<(u64, u64)> {
    use nix::sys::resource::{Resource, getrlimit, setrlimit};
    let (soft, hard) = getrlimit(Resource::RLIMIT_NOFILE).map_err(io::Error::from)?;
    let top = hard.min(MAX_OPEN_FILES);
    if soft >= top {
        return Ok((soft, soft));
    }
    let steps = [1 << 19, 245_760, 1 << 17, 1 << 16, 24_576, 10_240];
    let tries = std::iter::once(top).chain(steps.into_iter().filter(|s| *s < top));
    for want in tries.filter(|w| *w > soft) {
        if setrlimit(Resource::RLIMIT_NOFILE, want, hard).is_ok() {
            let (now, _) = getrlimit(Resource::RLIMIT_NOFILE).map_err(io::Error::from)?;
            return Ok((soft, now));
        }
    }
    Ok((soft, soft))
}

/// Parameters for [`serve`].
pub struct ServeConfig {
    /// Clax home the daemon serves from and writes `daemon.json` into.
    pub home: Home,
    /// Address to listen on.
    pub bind: IpAddr,
    /// First port tried; up to [`PORT_ATTEMPTS`] consecutive ports are tried
    /// when it is busy or another program holds it ([`port_held`]). 0 lets
    /// the OS choose.
    pub port: u16,
    /// Version reported by `/healthz` and recorded in `daemon.json`.
    pub version: &'static str,
    /// How often the stale watcher checks `daemon.json` (30 s in production).
    pub stale_check_interval: std::time::Duration,
    /// How often idle sessions with dead processes are ended (60 s in production).
    pub reap_interval: std::time::Duration,
    /// Where the daemon's `codex` is, for Codex tier 5 (`clax serve` uses
    /// [`clax_realtime::push::CodexPush::from_env`] on its own environment).
    pub codex: clax_realtime::push::CodexPush,
    /// The `sample` capability's provider and settings (`clax serve` uses
    /// [`clax_sample::Sampler::from_home`] on its own environment).
    pub sample: Arc<clax_sample::Sampler>,
    /// The web UI the daemon serves (`clax serve` passes the one the binary
    /// embeds, or a [`clax_core::embedded::DiskTree`] of `--web-dist`).
    pub web: Arc<dyn clax_core::embedded::FileTree>,
    /// Hosted mode ([`clax_http::hosted`]; `clax serve` uses
    /// [`clax_http::hosted::Hosted::from_config`] on the home's `[hosted]`), or
    /// `None` for the local daemon.
    pub hosted: Option<Arc<clax_http::hosted::Hosted>>,
    /// The DNS names the API answers to beside this machine's own (`clax
    /// serve` reads the home's `[serve] trusted_hosts`); empty for none.
    pub trusted_hosts: Vec<String>,
    /// Whether a request through `tailscale serve` on one of
    /// `trusted_hosts` is the viewer its tailnet login names (`clax serve`
    /// reads the home's `[serve] tailscale_identity`).
    pub tailscale_identity: bool,
    /// The tailnet login whose browser, through `tailscale serve` on one of
    /// `trusted_hosts`, is the owner's (`clax serve` reads the home's
    /// `[serve] owner_tailscale_login`); `None` for none.
    pub owner_tailscale_login: Option<String>,
    /// Whether a shell on one of `trusted_hosts` frames each artifact from
    /// a path of that host, sandboxed (`clax serve` reads the home's
    /// `[serve] trusted_host_frames`).
    pub trusted_host_frames: bool,
    /// Serve nothing but `/healthz`, static files and content by ID without
    /// a credential ([`clax_http::state::AppState::require_credential`]).
    pub require_credential: bool,
    /// The origins of an app that embeds the core ([`CoreConfig::embed`]),
    /// which its shell documents, content policy and bridge tags name;
    /// `None` for `clax serve`, but for the browser tests of the app's
    /// transport (`clax serve --embed-origins`, debug builds only).
    pub embed: Option<clax_http::state::EmbedOrigins>,
    /// Seed and update the Clax Quickstart ([`CoreConfig::quickstart`]);
    /// `clax serve` passes the home's `[gallery] quickstart`.
    pub quickstart: bool,
    /// A listening socket the daemon was handed to serve in place of
    /// binding `bind` and `port` (`clax serve --listen-stdin`: the socket
    /// launchd holds across the daemon's restarts); it must be on `bind`.
    pub inherited: Option<std::net::TcpListener>,
    /// Whether a client started this daemon because it found none (`clax
    /// serve` reads [`clax_core::daemon::AUTO_STARTED_ENV`], which the
    /// client's spawn sets). Such a daemon gives the home up to a
    /// supervised one ([`ServeConfig::inherited`]); see [`serve`].
    pub auto_started: bool,
    /// How the daemon is asked to stop. `Signals` is `clax serve`'s: SIGTERM,
    /// Ctrl-C and the shutdown route. `Embedded` is a daemon inside another
    /// app's process: only its control and the shutdown route, and no signal
    /// handler is installed, since the process's signals are the app's.
    pub stop: StopOn,
}

/// How the daemon is asked to stop. `Signals` is `clax serve`'s: SIGTERM,
/// Ctrl-C and the shutdown route. `Embedded` is a daemon inside another
/// app's process: only its control and the shutdown route, and no signal
/// handler is installed, since the process's signals are the app's.
pub enum StopOn {
    Signals,
    Embedded(EmbeddedControl),
}

/// What a host app holds to drive a daemon in its own process.
pub struct EmbeddedControl {
    /// `true` asks the daemon to stop, as SIGTERM does for `clax serve`;
    /// so does dropping the sender.
    pub stop: watch::Receiver<bool>,
    /// Each sender asks for one [`clax_store::Store::trim_memory`]; its
    /// report is sent back on it ([`TrimReport::default`] when the trim
    /// failed).
    pub trim: tokio::sync::mpsc::Receiver<std::sync::mpsc::Sender<TrimReport>>,
}

/// A stop asked of the daemon other than through the shutdown route.
type StopAsked = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>;

/// The future that completes when `stop` asks the daemon to stop. Under
/// [`StopOn::Signals`] it never does: [`serve`] installed the signal
/// handlers ([`stop_signals`]), which ask through the core's shutdown as
/// the shutdown route does. Under [`StopOn::Embedded`] it completes on the
/// control's stop, and a task answering the control's trim requests is
/// started on `store`.
fn stop_asked(
    stop: StopOn,
    store: &Arc<Store>,
) -> io::Result<(StopAsked, Option<tokio::task::JoinHandle<()>>)> {
    match stop {
        StopOn::Signals => Ok((Box::pin(std::future::pending()), None)),
        StopOn::Embedded(EmbeddedControl {
            stop: mut rx,
            mut trim,
        }) => {
            let store = store.clone();
            let trimmer = tokio::spawn(async move {
                while let Some(reply) = trim.recv().await {
                    let st = store.clone();
                    let report = match tokio::task::spawn_blocking(move || st.trim_memory()).await {
                        Ok(Ok(r)) => r,
                        Ok(Err(e)) => {
                            tracing::warn!(error = %e, "memory trim failed");
                            TrimReport::default()
                        }
                        Err(e) => {
                            tracing::warn!(error = %e, "memory trim failed");
                            TrimReport::default()
                        }
                    };
                    tracing::info!(
                        wal_frames = report.wal_frames,
                        checkpointed = report.checkpointed,
                        "trimmed memory"
                    );
                    let _ = reply.send(report);
                }
            });
            let asked = async move {
                while !*rx.borrow_and_update() {
                    if rx.changed().await.is_err() {
                        break;
                    }
                }
            };
            Ok((Box::pin(asked), Some(trimmer)))
        }
    }
}

/// The listener a daemon was handed ([`ServeConfig::inherited`]), on its
/// own port; an error when it is not on `bind`, so `daemon.json` never
/// names an address the daemon does not listen on.
fn inherited_listener(
    l: std::net::TcpListener,
    bind: IpAddr,
) -> io::Result<tokio::net::TcpListener> {
    let addr = l.local_addr()?;
    if addr.ip() != bind {
        return Err(io::Error::new(
            io::ErrorKind::AddrNotAvailable,
            format!("the socket the daemon was handed is on {addr}, not {bind}"),
        ));
    }
    l.set_nonblocking(true)?;
    tracing::info!(%addr, "serving the socket the daemon was handed");
    tokio::net::TcpListener::from_std(l)
}

/// Binds the first port of [`port_range`]`(start)` that no other program
/// holds ([`port_held`]) and that binds; `start` 0 lets the OS choose.
async fn bind_first_free(bind: IpAddr, start: u16) -> io::Result<tokio::net::TcpListener> {
    if start == 0 {
        return tokio::net::TcpListener::bind(SocketAddr::new(bind, 0)).await;
    }
    let mut last = None;
    for port in port_range(start) {
        let held = tokio::task::spawn_blocking(move || port_held(port))
            .await
            .unwrap_or(false);
        if held {
            tracing::warn!(port, "another program holds the port; trying the next");
            last = Some(io::Error::new(
                io::ErrorKind::AddrInUse,
                format!("port {port} is held by another program"),
            ));
            continue;
        }
        match tokio::net::TcpListener::bind(SocketAddr::new(bind, port)).await {
            Ok(l) => return Ok(l),
            Err(e) if e.kind() == io::ErrorKind::AddrInUse => last = Some(e),
            Err(e) => return Err(e),
        }
    }
    Err(last.unwrap_or_else(|| io::Error::other("no port")))
}

/// Runs the daemon until shutdown is requested, a newer daemon takes over,
/// `daemon.json` is missing on two consecutive stale checks (its home directory
/// was deleted), or [`ServeConfig::stop`] asks it to: a termination signal
/// under [`StopOn::Signals`], its control under [`StopOn::Embedded`].
///
/// `daemon.json` is written exactly once, at startup. That write-once invariant is what
/// makes the stale watcher race-free: a different live pid in the file can only mean
/// another daemon started after this one.
pub async fn serve(
    cfg: ServeConfig,
    ready: Option<oneshot::Sender<DaemonInfo>>,
) -> anyhow::Result<()> {
    cfg.home.ensure_dirs()?;
    // One daemon per home, decided before anything opens the database or
    // the journal: a second one (a client's, beside a supervisor's) exits
    // here rather than copy and migrate the database beside the first.
    // Held until this returns, after daemon.json is gone. A supervised
    // daemon asks a holder a client started to stop and takes the home.
    let role = if cfg.inherited.is_some() {
        ServeRole::Supervised
    } else if cfg.auto_started {
        ServeRole::AutoStarted
    } else {
        ServeRole::Explicit
    };
    let mut serve_lock = take_serve_lock(&cfg.home, role).await?;
    // Until it serves, whoever started this daemon follows it in
    // starting.json: a first start after an upgrade may record the audit
    // backfill first.
    let mut starting = Starting::begin(&cfg.home);
    match raise_open_file_limit() {
        Ok((before, after)) => tracing::info!(before, after, "open file limit"),
        Err(e) => tracing::warn!(error = %e, "could not read or raise the open file limit"),
    }
    let listener = match cfg.inherited {
        Some(l) => inherited_listener(l, cfg.bind)?,
        None => bind_first_free(cfg.bind, cfg.port).await?,
    };
    let port = listener.local_addr()?.port();
    serve_lock.set_port(port)?;
    let core = Core::start(
        CoreConfig {
            home: cfg.home.clone(),
            version: cfg.version,
            reap_interval: cfg.reap_interval,
            codex: cfg.codex,
            sample: cfg.sample,
            web: cfg.web,
            hosted: cfg.hosted,
            trusted_hosts: cfg.trusted_hosts,
            tailscale_identity: cfg.tailscale_identity,
            owner_tailscale_login: cfg.owner_tailscale_login,
            trusted_host_frames: cfg.trusted_host_frames,
            require_credential: cfg.require_credential,
            bind: cfg.bind,
            port,
            embed: cfg.embed,
            quickstart: cfg.quickstart,
            catalog_url: None,
        },
        &mut |p| starting.progress(p),
    )
    .await?;
    drop(starting);
    // Every way out after the core started stops it: its tasks, journal
    // and listeners run on the caller's runtime, which may outlive this.
    let serving = Serving {
        home: cfg.home,
        bind: cfg.bind,
        version: cfg.version,
        stale_check_interval: cfg.stale_check_interval,
        stop: cfg.stop,
    };
    let home = serving.home.clone();
    // A daemon stopped by signals handles them until the core has stopped:
    // one sent once shutdown has begun ends the process.
    let signals = match &serving.stop {
        StopOn::Signals => match stop_signals(&home, core.shutdown_handle()) {
            Ok(s) => Some(s),
            Err(e) => {
                core.stop().await;
                return Err(e.into());
            }
        },
        StopOn::Embedded(_) => None,
    };
    let served = serve_core(serving, &core, listener, port, ready).await;
    if signals.is_some() {
        // The process exits once this returns: a store call that does not
        // finish is left to that exit.
        if !core.stop_bounded(STORE_STOP_TIMEOUT).await {
            tracing::warn!("store calls did not finish in time; exiting");
        }
    } else {
        core.stop().await;
    }
    // Only once the journal has synced and the store has closed (or, for a
    // daemon about to exit, given up on): a client that finds no
    // daemon.json may start another daemon on the home.
    if read_daemon_info(&home).map(|i| i.pid) == Some(std::process::id()) {
        remove_daemon_info(&home);
    }
    drop(signals);
    drop(serve_lock);
    served
}

/// The home's [`ServeLock`] for a daemon of `role`, waiting while another
/// daemon holds it:
///
/// - a [`ServeRole::Supervised`] daemon (handed the socket its supervisor
///   holds, which no other daemon serves) asks a holder that is not
///   supervised to stop, through `POST /api/admin/shutdown` with the token
///   of the `daemon.json` its pid and port name, then with SIGTERM
///   ([`EVICT_SIGTERM_AFTER`] after it was seen when it took no request,
///   [`EVICT_DRAIN_WAIT`] after it took one), and waits up to
///   [`EVICT_WAIT`] for each such holder (at most [`EVICT_LIMIT`] in all).
///   A lock with no record is taken as held by the `clax serve` that
///   `daemon.json` names when its command line has no `--listen-stdin`
///   ([`unrecorded_holder`]);
/// - a [`ServeRole::AutoStarted`] daemon gives up at once to a supervised
///   holder;
/// - otherwise (two supervised daemons included) it waits up to
///   [`SERVE_LOCK_WAIT`] for a holder that is draining, then fails.
async fn take_serve_lock(home: &Home, role: ServeRole) -> anyhow::Result<ServeLock> {
    /// The holder a supervised daemon is evicting, and how far it got.
    struct Evicting {
        holder: ServeLockHolder,
        since: Instant,
        /// When it took the shutdown request.
        asked: Option<Instant>,
        signalled: bool,
    }
    let started = Instant::now();
    let mut deadline = started + SERVE_LOCK_WAIT;
    let mut evicting: Option<Evicting> = None;
    loop {
        let h = home.clone();
        if let Some(lock) =
            tokio::task::spawn_blocking(move || ServeLock::try_acquire(&h, role)).await??
        {
            return Ok(lock);
        }
        let now = Instant::now();
        let holder = match ServeLock::holder(home) {
            None if role == ServeRole::Supervised => unrecorded_holder(home),
            recorded => recorded,
        };
        match holder {
            Some(holder)
                if role == ServeRole::AutoStarted && holder.role == ServeRole::Supervised =>
            {
                tracing::info!(
                    pid = holder.pid,
                    "a supervised daemon serves the home; this auto-started one exits"
                );
                return Err(ServeLock::held_error(home).into());
            }
            Some(holder)
                if role == ServeRole::Supervised && holder.role != ServeRole::Supervised =>
            {
                if evicting.as_ref().is_none_or(|e| e.holder.pid != holder.pid)
                    && now < started + EVICT_LIMIT
                {
                    tracing::warn!(
                        pid = holder.pid,
                        role = ?holder.role,
                        "a daemon that is not supervised holds the home; asking it to stop"
                    );
                    deadline = deadline.max(now + EVICT_WAIT);
                    evicting = Some(Evicting {
                        holder: holder.clone(),
                        since: now,
                        asked: None,
                        signalled: false,
                    });
                }
                if let Some(e) = evicting.as_mut().filter(|e| e.holder.pid == holder.pid) {
                    // The port is recorded once the holder has its listener.
                    e.holder.port = holder.port;
                    if e.asked.is_none() && ask_to_stop(home, &e.holder).await {
                        e.asked = Some(now);
                    }
                    // One that took the request is draining (its SSE
                    // clients, its journal, its store): a signal now would
                    // end it mid-drain, so it gets as long as a client's
                    // replacement gives it.
                    let signal_at = match e.asked {
                        Some(at) => at + EVICT_DRAIN_WAIT,
                        None => e.since + EVICT_SIGTERM_AFTER,
                    };
                    if !e.signalled && now >= signal_at {
                        e.signalled = true;
                        if clax_core::daemon::is_other_clax_serve(e.holder.pid) {
                            tracing::warn!(
                                pid = e.holder.pid,
                                "it has not stopped; sending SIGTERM"
                            );
                            let _ = nix::sys::signal::kill(
                                nix::unistd::Pid::from_raw(e.holder.pid as i32),
                                nix::sys::signal::Signal::SIGTERM,
                            );
                        }
                    }
                }
            }
            _ => {}
        }
        if now >= deadline {
            return Err(ServeLock::held_error(home).into());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// The holder of a lock whose file holds no record (a build from before
/// the record, which also empties the file when it only tries the lock),
/// as `daemon.json` names it: a running `clax serve` of another process
/// whose command line has no `--listen-stdin`, taken as not supervised.
fn unrecorded_holder(home: &Home) -> Option<ServeLockHolder> {
    let info = read_daemon_info(home)?;
    let args = clax_core::daemon::process_args(info.pid)?;
    let supervised = args.iter().any(|a| a == "--listen-stdin");
    (clax_core::daemon::is_other_clax_serve(info.pid) && !supervised).then_some(ServeLockHolder {
        pid: info.pid,
        role: ServeRole::Explicit,
        port: Some(info.port),
    })
}

/// Posts `/api/admin/shutdown` to the daemon `holder` names, with the token
/// of the home's `daemon.json` when that record is the holder's (its pid
/// and port): true once the daemon has taken the request.
async fn ask_to_stop(home: &Home, holder: &ServeLockHolder) -> bool {
    let Some(info) =
        read_daemon_info(home).filter(|i| i.pid == holder.pid && Some(i.port) == holder.port)
    else {
        return false;
    };
    let url = format!(
        "http://{}:{}/api/admin/shutdown",
        clax_core::daemon::probe_host(&info.bind),
        info.port
    );
    let Ok(client) = reqwest::Client::builder()
        .timeout(Duration::from_secs(2))
        .no_proxy()
        .build()
    else {
        return false;
    };
    match client.post(url).bearer_auth(&info.token).send().await {
        Ok(r) if r.status().is_success() => true,
        Ok(r) => {
            tracing::warn!(status = %r.status(), "the holder refused the shutdown request");
            false
        }
        Err(e) => {
            tracing::warn!(error = %e, "the holder did not take the shutdown request");
            false
        }
    }
}

/// What [`serve_core`] takes of a [`ServeConfig`] the core did not.
struct Serving {
    home: Home,
    bind: IpAddr,
    version: &'static str,
    stale_check_interval: Duration,
    stop: StopOn,
}

/// [`serve`] once its core started: `daemon.json`, the listener, the
/// stale watcher and the drain, until shutdown. [`serve`] removes
/// `daemon.json`, when it is still this process's, after the core stops.
async fn serve_core(
    cfg: Serving,
    core: &Core,
    listener: tokio::net::TcpListener,
    port: u16,
    ready: Option<oneshot::Sender<DaemonInfo>>,
) -> anyhow::Result<()> {
    let state = core.state();
    let info = DaemonInfo {
        port,
        pid: std::process::id(),
        token: state.token.clone(),
        started_at: state.started_at.clone(),
        bind: cfg.bind.to_string(),
        version: cfg.version.to_string(),
        exe: std::env::current_exe()
            .and_then(|p| p.canonicalize())
            .ok()
            .map(|p| p.display().to_string()),
        commit: Some(clax_core::build_commit().to_string()),
    };
    write_daemon_info(&cfg.home, &info)?;
    let (asked, trimmer) = stop_asked(cfg.stop, &state.store)?;
    let app = core.router();
    let mut shutdown_rx = core.shutdown_requested();
    if let Some(tx) = ready {
        let _ = tx.send(info.clone());
    }
    tracing::info!(port, "clax daemon listening");

    let home = cfg.home.clone();
    let interval = cfg.stale_check_interval;
    let stale = tokio::spawn(async move {
        let mut missing = 0u32;
        loop {
            tokio::time::sleep(interval).await;
            match read_daemon_info(&home) {
                Some(other) => {
                    missing = 0;
                    if other.pid != std::process::id() && pid_alive(other.pid) {
                        tracing::warn!(
                            other = other.pid,
                            "another daemon owns daemon.json; exiting"
                        );
                        return;
                    }
                }
                None => {
                    missing += 1;
                    if missing >= 2 {
                        tracing::warn!("daemon.json is missing; exiting");
                        return;
                    }
                }
            }
        }
    });

    let (fired_tx, fired_rx) = oneshot::channel::<()>();
    let begin = core.shutdown_handle();
    let server = axum::serve(
        clax_http::auth::TunedListener(listener),
        app.into_make_service_with_connect_info::<clax_http::auth::Conn>(),
    )
    .with_graceful_shutdown(async move {
        tokio::select! {
            _ = async {
                while !*shutdown_rx.borrow_and_update() {
                    if shutdown_rx.changed().await.is_err() {
                        break;
                    }
                }
            } => {}
            _ = stale => {}
            _ = asked => {}
        }
        // Tell open SSE streams to end, and start the drain deadline.
        let _ = begin.send(true);
        let _ = fired_tx.send(());
    });
    // Graceful shutdown waits for every open connection; bound the drain so a
    // lingering client cannot keep the daemon alive.
    let drain_deadline = async {
        if fired_rx.await.is_ok() {
            tokio::time::sleep(DRAIN_TIMEOUT).await;
        } else {
            std::future::pending::<()>().await;
        }
    };
    tokio::select! {
        res = server => res?,
        _ = drain_deadline => tracing::warn!("connections did not drain in time; exiting"),
    }
    if let Some(t) = trimmer {
        t.abort();
    }
    Ok(())
}

/// Under [`StopOn::Signals`], the daemon's SIGTERM and SIGINT handling
/// ([`stop_signals`]) until dropped.
struct StopSignals {
    forward: tokio::task::JoinHandle<()>,
    handle: tokio::task::JoinHandle<()>,
}

impl Drop for StopSignals {
    fn drop(&mut self) {
        self.forward.abort();
        self.handle.abort();
    }
}

/// Installs the SIGTERM and SIGINT handlers at once, so a signal sent once
/// the daemon is ready is never missed: the first begins shutdown (sends
/// `true` on `shutdown`, as `POST /api/admin/shutdown` does), and any once
/// shutdown has begun ends the process ([`on_signals`]), removing `home`'s
/// `daemon.json` when it is still this process's.
fn stop_signals(home: &Home, shutdown: watch::Sender<bool>) -> io::Result<StopSignals> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut sigterm = signal(SignalKind::terminate())?;
    let mut sigint = signal(SignalKind::interrupt())?;
    let (signal_tx, signal_rx) = tokio::sync::mpsc::unbounded_channel();
    let forward = tokio::spawn(async move {
        loop {
            let got = tokio::select! {
                s = sigterm.recv() => s,
                s = sigint.recv() => s,
            };
            if got.is_none() || signal_tx.send(()).is_err() {
                return;
            }
        }
    });
    let exit_home = home.clone();
    let handle = tokio::spawn(on_signals(signal_rx, shutdown, move || {
        tracing::warn!("a stop signal while shutting down; exiting now");
        if read_daemon_info(&exit_home).map(|i| i.pid) == Some(std::process::id()) {
            remove_daemon_info(&exit_home);
        }
        std::process::exit(1);
    }));
    Ok(StopSignals { forward, handle })
}

/// Handles the stop signals `signals` delivers: the first begins shutdown
/// (sends `true` on `shutdown`); one once shutdown has begun, by a signal
/// or by `POST /api/admin/shutdown`, calls `exit`, so a drain that does not
/// end never outlasts a second request to stop.
async fn on_signals(
    mut signals: tokio::sync::mpsc::UnboundedReceiver<()>,
    shutdown: watch::Sender<bool>,
    exit: impl FnOnce(),
) {
    while signals.recv().await.is_some() {
        if *shutdown.borrow() {
            exit();
            return;
        }
        shutdown.send_replace(true);
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use crate::core::stop_store;

    #[test]
    fn a_wall_clock_jump_past_monotonic_time_is_a_sleep() {
        let m = Duration::from_secs(60);
        assert!(!slept(m, m), "an ordinary pass");
        assert!(!slept(m + SLEEP_SLACK, m), "within the slack");
        assert!(slept(Duration::from_secs(3600), m), "an hour asleep");
        assert!(!slept(Duration::ZERO, m), "a clock set back");
    }

    #[test]
    fn the_worker_stack_size_is_the_larger_of_ours_and_the_environments() {
        assert_eq!(stack_size_for(None), WORKER_STACK_SIZE, "unset");
        assert_eq!(stack_size_for(Some("1048576")), WORKER_STACK_SIZE);
        assert_eq!(stack_size_for(Some("16777216")), 16 << 20);
        for garbage in ["", "16M", "-1"] {
            assert_eq!(stack_size_for(Some(garbage)), WORKER_STACK_SIZE);
        }
    }

    #[tokio::test]
    async fn daemon_json_goes_only_once_the_core_has_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at(dir.path().join("ax"));
        let present = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let (seen, ours) = (present.clone(), home.clone());
        *crate::core::STOPPED.lock().unwrap() = Some(Box::new(move |h: &Home| {
            if h.root() == ours.root() {
                seen.lock().unwrap().push(ours.daemon_json().exists());
            }
        }));
        let (stop, stop_rx) = watch::channel(false);
        let (_trim, trim_rx) = tokio::sync::mpsc::channel(1);
        let cfg = ServeConfig {
            home: home.clone(),
            bind: IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
            port: 0,
            version: "test",
            stale_check_interval: Duration::from_secs(30),
            reap_interval: Duration::from_secs(60),
            codex: Default::default(),
            sample: std::sync::Arc::new(clax_sample::Sampler::disabled()),
            web: std::sync::Arc::new(clax_core::embedded::MemTree::default()),
            hosted: None,
            trusted_hosts: Vec::new(),
            tailscale_identity: false,
            owner_tailscale_login: None,
            trusted_host_frames: false,
            require_credential: false,
            embed: None,
            quickstart: false,
            inherited: None,
            auto_started: false,
            stop: StopOn::Embedded(EmbeddedControl {
                stop: stop_rx,
                trim: trim_rx,
            }),
        };
        let (tx, rx) = oneshot::channel();
        let served = tokio::spawn(serve(cfg, Some(tx)));
        rx.await.unwrap();
        stop.send(true).unwrap();
        served.await.unwrap().unwrap();
        assert_eq!(
            *present.lock().unwrap(),
            [true],
            "daemon.json was there when the core had stopped"
        );
        assert!(read_daemon_info(&home).is_none(), "and is gone after");
    }

    #[tokio::test]
    async fn a_signal_begins_shutdown_and_one_after_it_has_begun_exits() {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let (shutdown, mut begun) = watch::channel(false);
        let (exited_tx, exited) = oneshot::channel();
        let task = tokio::spawn(on_signals(rx, shutdown, move || {
            let _ = exited_tx.send(());
        }));
        tx.send(()).unwrap();
        begun.wait_for(|v| *v).await.unwrap();
        tx.send(()).unwrap();
        exited.await.expect("the second signal exits");
        task.await.unwrap();
    }

    #[tokio::test]
    async fn a_signal_after_a_requested_shutdown_exits() {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let (shutdown, _begun) = watch::channel(false);
        // `POST /api/admin/shutdown` sends on the same sender.
        shutdown.send_replace(true);
        let (exited_tx, exited) = oneshot::channel();
        let task = tokio::spawn(on_signals(rx, shutdown, move || {
            let _ = exited_tx.send(());
        }));
        tx.send(()).unwrap();
        exited.await.expect("a signal during shutdown exits");
        task.await.unwrap();
    }

    // Real time: a paused clock does not advance while a blocking task runs.
    #[tokio::test]
    async fn the_store_stop_gives_up_on_a_call_that_does_not_finish() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at(dir.path().join("ax"));
        home.ensure_dirs().unwrap();
        let store = Arc::new(Store::open(&home).unwrap());
        let (started_tx, started) = oneshot::channel();
        let (release, held) = std::sync::mpsc::channel::<()>();
        let call = tokio::spawn({
            let store = store.clone();
            async move {
                store
                    .call(move |_| {
                        let _ = started_tx.send(());
                        let _ = held.recv();
                        Ok(())
                    })
                    .await
            }
        });
        started.await.unwrap();
        assert!(
            !stop_store(store, Duration::from_millis(50)).await,
            "a call still running is not waited for past the bound"
        );
        release.send(()).unwrap();
        call.await.unwrap().unwrap();
    }

    #[test]
    fn the_open_file_limit_ends_at_or_above_where_it_began() {
        let (before, after) = raise_open_file_limit().unwrap();
        assert!(after >= before);
        let (again, _) = raise_open_file_limit().unwrap();
        assert_eq!(again, after);
    }
}
