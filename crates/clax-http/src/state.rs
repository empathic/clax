use crate::wrap_cache::WrapCache;
use clax_core::feedback::Touched;
use clax_core::{EventBus, Home};
use clax_realtime::feedback::{FeedbackCtx, sessions_stop};
use clax_store::Store;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// How long one request to a connected remote may take when an agent's
/// call waits on it ([`AppState::remote_deadline`]): 20 s. The MCP shim
/// and the CLI give the daemon 30 s (`clax_mcp::client`'s request
/// timeout), so a remote that takes the connection and never answers is
/// reported as `remote_unreachable` with 10 s to spare for the daemon's
/// own work and the answer's way back, rather than as the daemon timing
/// out. A remote of ours answers a read in well under a second; 20 s
/// still covers a slow network or a cold Worker. Pushes, uploads and the
/// linked threads' sync (whose long polls wait 25 s there) keep the
/// public client's longer deadline (`clax_server::public`).
pub const REMOTE_DEADLINE: Duration = Duration::from_secs(20);

/// How long a gallery page's load waits for the routes its bootstrap block
/// asks (`clax_server::shell::gallery`), all of them together
/// ([`AppState::gallery_boot_budget`]): 300 ms. The routes answer in
/// process and at once, from the store, in a few milliseconds each when it
/// is not busy, so a healthy daemon fills every field well inside it; a
/// route that is stuck (a busy store, a large gallery's list, a hosted
/// instance's first feedback configuration) holds the page no longer than
/// a pause a person barely notices on a navigation, and the shell asks it
/// itself, one round trip later. Longer would hold the page's static frame
/// back for a field the shell can fetch; shorter would drop fields a
/// loaded but healthy store still answers.
pub const GALLERY_BOOT_BUDGET: Duration = Duration::from_millis(300);

/// The visibility generation (spec 2026-10-08-multi-agent-multi-person
/// M17): the store's counter, bumped by every committed change to what an
/// agent may see, and a notification of each bump for waking the waiters
/// whose view it changed. The store tells it on its writer, so it only
/// wakes waiters (`Notify::notify_waiters`): no receiver holds anything the
/// writer waits for.
#[derive(Clone)]
pub struct VisGen {
    counter: Arc<AtomicU64>,
    changed: Arc<tokio::sync::Notify>,
}

impl VisGen {
    /// The generation of `store`, listening for its bumps (it replaces any
    /// visibility listener `store` had).
    pub fn install(store: &Store) -> VisGen {
        let changed = Arc::new(tokio::sync::Notify::new());
        let wake = changed.clone();
        store.set_visibility_listener(move |_| wake.notify_waiters());
        VisGen {
            counter: store.visibility_counter(),
            changed,
        }
    }

    /// The current generation: read it before building a `Visibility`, so
    /// a change committed meanwhile makes the result stale, never missed.
    pub fn current(&self) -> u64 {
        self.counter.load(Ordering::Acquire)
    }

    /// Waits until the generation is past `seen` (one a waiter read with
    /// [`VisGen::current`] before it last built its view), and returns the
    /// new generation. Each round makes its wake-up before it reads the
    /// generation, so a bump between the read and the wait still wakes it:
    /// a waiter cannot get that order wrong. Returns at once when the
    /// generation already moved.
    pub async fn wait_after(&self, seen: u64) -> u64 {
        loop {
            // Made first: `notify_waiters` wakes every future that exists
            // when it runs, polled or not.
            let bump = self.changed.notified();
            let now = self.current();
            if now != seen {
                return now;
            }
            bump.await;
        }
    }
}

/// The origins an app embedding the core gives its WebViews: the shell's,
/// and each artifact's content origin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmbedOrigins {
    /// The shell's origin, e.g. "https://app.clax.invalid" or "clax://app".
    pub shell: String,
    /// An artifact's content origin with `{id}` for its ID, e.g.
    /// "https://{id}.c.clax.invalid" or "clax://{id}.c".
    pub content: String,
}

impl EmbedOrigins {
    /// The content origin of artifact `id`.
    pub fn content_of(&self, id: &str) -> String {
        self.content.replace("{id}", id)
    }

    /// The content origins as site hosts: the scheme and the domain of a
    /// `content` of the form `<scheme>://{id}.<domain>` (no port, path or
    /// user), which the core serves each artifact's site on; `None` for any
    /// other form.
    pub fn site_hosts(&self) -> Option<(&str, &str)> {
        let (scheme, rest) = self.content.split_once("://")?;
        let domain = rest.strip_prefix("{id}.")?;
        let plain = |s: &str| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
        };
        (plain(scheme) && plain(domain) && !domain.starts_with('.')).then_some((scheme, domain))
    }
}

/// Where the instance's own feedback integration (spec
/// 2026-10-29-feedback-loop-design §10.2) takes what it files with.
/// `clax_server::integrations::feedback` is the code that reads it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum InstanceFeedback {
    /// None was configured: a hosted instance makes its own queue and
    /// service grant and keeps them in its store
    /// (`clax_store::Store::own_feedback`), for its public origin; on any
    /// other the integration is off.
    #[default]
    Own,
    /// The host configured it (`[feedback]` in `config.toml`, or the
    /// Worker's `CLAX_FEEDBACK_QUEUE` and `CLAX_FEEDBACK_SERVICE_GRANT`).
    Configured(Arc<FeedbackIntegration>),
    /// Off: the host's configuration of it did not check.
    Off,
}

/// What the instance's own feedback integration files with (spec
/// 2026-10-29-feedback-loop-design §10.2): the queue its people report
/// problems with Clax into, the service grant it mints their reporter
/// tokens with, and the origin those tokens are bound to, as configured
/// or as a hosted instance makes them for itself ([`InstanceFeedback`]).
#[derive(Clone, PartialEq, Eq)]
pub struct FeedbackIntegration {
    /// The queue's ID.
    pub queue_id: String,
    /// The service grant's token (`cxq_…`).
    pub grant_token: String,
    /// The service grant's Ed25519 key, PKCS#8 v2.
    pub grant_key_pkcs8: Vec<u8>,
    /// The instance's base URL: the mint is sent to it and signed for its
    /// host.
    pub instance: String,
    /// The page origin the reporter tokens are minted for, one of the
    /// queue's origins (the instance's own, for its own shell).
    pub origin: String,
}

impl std::fmt::Debug for FeedbackIntegration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FeedbackIntegration")
            .field("queue_id", &self.queue_id)
            .field("grant_token", &"…")
            .field("grant_key_pkcs8", &"…")
            .field("instance", &self.instance)
            .field("origin", &self.origin)
            .finish()
    }
}

#[derive(Clone)]
pub struct AppState {
    pub store: Arc<Store>,
    pub home: Home,
    pub token: String,
    /// Every request but [`crate::auth::open_without_credential`]'s needs a
    /// credential, `GET /api/token` included ([`crate::auth::require_credential`]);
    /// `clax serve --require-credential`, off by default.
    pub require_credential: bool,
    pub events: EventBus,
    pub started_at: String,
    pub version: &'static str,
    /// Flips to `true` when the daemon begins shutting down; long-lived streams end on it.
    pub shutdown: tokio::sync::watch::Receiver<bool>,
    pub wrap_cache: Arc<WrapCache>,
    /// The web UI the shell routes serve (`clax_server::shell`): the binary's
    /// embedded one, or a directory read from disk.
    pub web: Arc<dyn clax_core::embedded::FileTree>,
    /// The quickstart page the web UI carries, when the core seeds and
    /// updates it ([`clax_server::quickstart`]); `None` from
    /// [`AppState::assemble`].
    pub quickstart: Option<Arc<clax_core::quickstart::Release>>,
    /// Deadline for ordinary `/api` requests.
    pub request_timeout: Duration,
    /// Deadline for the publish routes and asset upload.
    pub publish_timeout: Duration,
    /// How long a gallery page's load waits for its bootstrap block's
    /// routes, all together, before it is sent with what answered
    /// ([`GALLERY_BOOT_BUDGET`] by default); never longer than
    /// [`AppState::request_timeout`].
    pub gallery_boot_budget: Duration,
    /// Deadline for each request an agent's call makes to a connected
    /// remote through this daemon ([`REMOTE_DEADLINE`] in the daemon):
    /// reads, comments, watches and sign-ins.
    pub remote_deadline: Duration,
    /// Interval between SSE keep-alive comments on `/api/events` (15 s in the daemon).
    pub sse_keep_alive: Duration,
    /// Base URL (`http://<host>:<port>`, no trailing slash) at which this daemon
    /// reaches its own API; the `/mcp` tools call the REST API through it.
    pub self_base: String,
    /// Base URL a browser on this machine uses to reach the daemon; tool results
    /// build artifact URLs from it.
    pub browser_base: String,
    /// Long-polls waiting for feedback, by session.
    pub feedback_waiters: Arc<clax_realtime::feedback::FeedbackWaiters>,
    /// Sessions with a `clax feedback follow` connected (Grok's tier 5).
    pub followers: Arc<clax_realtime::feedback::Followers>,
    /// Held while delivery states are read and sent
    /// ([`clax_realtime::feedback::FeedbackCtx::states`]).
    pub feedback_states: Arc<std::sync::Mutex<()>>,
    /// The store time up to which lapsed queue leases have been announced
    /// ([`AppState::sweep`]); starts at the state's creation, as views
    /// opened later fetch the reports anew.
    pub leases_announced: Arc<std::sync::Mutex<String>>,
    /// Where the daemon's `codex` is; Codex tier 5 is off without it.
    pub codex: Arc<clax_realtime::push::CodexPush>,
    /// Working records (spec §10 "Working"), in memory.
    pub working: Arc<clax_core::working::Working>,
    /// Agents' drafts (spec 2026-10-11-clax-dev-hosted-design §16.4), in memory.
    pub drafts: Arc<clax_core::drafts::Drafts>,
    /// Viewer presence (spec §10 "Presence"), in memory.
    pub presence: Arc<clax_core::presence::Presence>,
    /// The live rooms of the `room` capability (memory only).
    pub rooms: Arc<clax_realtime::room::Rooms>,
    /// The live layers between people on an artifact (memory only).
    pub live_layers: Arc<clax_realtime::live_layers::LiveLayers>,
    /// The `sample` capability's provider and settings.
    pub sample: Arc<clax_sample::Sampler>,
    /// The `net` capability's fetcher ([`crate::net::Net::default`] in the daemon);
    /// none on wasm32, where a Durable Object has no sockets of its own.
    #[cfg(not(target_arch = "wasm32"))]
    pub net: Arc<crate::net::Net>,
    /// The multiplexed event stream's topics and streams (`/api/stream`);
    /// fed by `events` once [`clax_realtime::stream::Hub::listen`] has run.
    pub stream: Arc<clax_realtime::stream::Hub>,
    /// Every artifact's live seats (spec 2026-10-11-clax-dev-hosted-design
    /// §16.1), held by the streams once [`crate::seats::install`] has run.
    pub seats: Arc<crate::seats::LiveSeats>,
    /// The long-lived connections each client of a hosted daemon holds
    /// ([`crate::socket_caps`]).
    pub sockets: Arc<crate::socket_caps::SocketCaps>,
    /// Every live page's artifact ID (spec 2026-10-05-chrome-overlay-design
    /// L10), for hiding them from the LAN and serving their snapshots.
    pub live_ids: Arc<clax_realtime::live::LiveIds>,
    /// The Clax extension's live credentials, by hash (spec
    /// 2026-10-05-chrome-overlay-design §5.3).
    pub ext_creds: Arc<crate::extension::Credentials>,
    /// The live owner browser sessions of a local daemon, by hash
    /// ([`crate::local_trust`]).
    pub owner_sessions: Arc<crate::local_trust::OwnerSessions>,
    /// Where `GET /login` reads which user owns a redeeming connection's
    /// socket ([`crate::peer_user`]): `/proc` on Linux, where the opener
    /// takes a login link on its command line; None elsewhere, where the
    /// link reaches no command line and the check is skipped.
    pub proc_root: Option<std::path::PathBuf>,
    /// The extension ID in effect for this daemon's home (spec L15): the only
    /// extension that may pair.
    pub extension_id: String,
    /// Polls waiting on each agent question (spec
    /// 2026-10-06-agent-questions-and-inbox §6.1).
    pub questions: Arc<clax_realtime::questions::QuestionWaiters>,
    /// How long a mirrored (hook) question stays open with no poll waiting
    /// on it before it is withdrawn (5 s in the daemon).
    pub question_grace: Duration,
    /// The timers of question polls and graces ([`clax_realtime::questions::TokioSleeper`]
    /// in the daemon).
    pub question_sleeper: Arc<dyn clax_realtime::questions::Sleeper>,
    /// Where question code reads the time, such as a late answer's age
    /// ([`clax_core::working::SystemClock`] in the daemon).
    pub question_clock: Arc<dyn clax_core::working::Clock>,
    /// `[questions] terminal_after_s`, read when the daemon starts.
    pub terminal_after_s: u64,
    /// The latency gate's calibration database, built on first use
    /// (`clax_server::routes::perf`).
    pub calibration: crate::perf::Slot,
    /// How long the gateway's latest signature verifications took, for the
    /// latency gate (`clax_server::routes::perf::verify_times`).
    pub verify_times: Arc<crate::perf::VerifyTimes>,
    /// The journal appender's wake-up, which `store` nudges after each
    /// commit that recorded an audit event.
    pub audit_wake: Arc<crate::audit::AuditWake>,
    /// The journal appender's state, for `GET /api/toolpath/status`.
    pub journal: Arc<crate::audit::JournalStatus>,
    /// What bounds the audit exports: one at a time, a stall limit and a
    /// time limit.
    pub exports: Arc<crate::exports::Exports>,
    /// How Claude Code's call-ID reports wait for their `tool.call`.
    pub call_ids: Arc<clax_realtime::call_ids::CallIdWait>,
    /// The address the daemon listens on: invites need one other than
    /// loopback (spec §6.2).
    pub bind: std::net::IpAddr,
    /// The port the daemon listens on.
    pub port: u16,
    /// The address invites name; `None` to use the bound one or, for an
    /// unspecified bind, the machine's LAN address at each invite.
    pub lan_host: Option<std::net::IpAddr>,
    /// The grant flow's token index and nonce caches (spec §6.4, §6.6).
    pub grant_auth: Arc<crate::grant_auth::GrantAuth>,
    /// The bounds on agents' unverified request bodies (spec §6.6).
    pub agent_gate: Arc<crate::agent::Gate>,
    /// The visibility generation (spec 2026-10-08-multi-agent-multi-person M17).
    pub vis_gen: VisGen,
    /// Hosted mode ([`crate::hosted`]); `None` for the local daemon.
    pub hosted: Option<Arc<crate::hosted::Hosted>>,
    /// What a hosted Clax says about the Clax app: its app links and store
    /// pages (`[hosted] app_links` and `stores`, or the Worker's vars),
    /// which the host sets after [`AppState::assemble`]; none by default.
    pub clax_app: Arc<clax_core::config::ClaxApp>,
    /// The build identity the host was given, which `/healthz` reports as
    /// `build`: on a Worker the `CLAX_BUILD` var a deploy sets, unique to
    /// each upload, which the host sets after [`AppState::assemble`]; `None`
    /// by default.
    pub build: Option<String>,
    /// The origins of the app that embeds this core, which its shell
    /// documents and content policy name; `None` for a daemon.
    pub embed: Option<EmbedOrigins>,
    /// The host's git remotes ([`crate::git_remotes`]), once it installs
    /// them; empty on the native daemon.
    pub git_remotes: Arc<crate::git_remotes::Slot>,
    /// Linked threads' sync with remotes (`clax_server::linked`); idle on a
    /// hosted daemon.
    pub linked: Arc<clax_realtime::linked::Linked>,
    /// Other Clax instances' discovery answers (`clax_server::resolve`), in
    /// memory, their negative answers expiring on the state's clock.
    pub discovery: Arc<crate::discovery_cache::DiscoveryCache>,
    /// Connection requests' sign-in drivers and Connect lock
    /// (`clax_server::routes::remote_requests`).
    pub remote_drivers: Arc<crate::remote_drivers::RemoteDrivers>,
    /// Where each artifact's app data is ([`crate::app_data_host`]):
    /// [`AppState::assemble`] sets the host's default (each artifact's file
    /// in the home natively), which a host with its own stores replaces.
    pub app_data: Arc<dyn crate::app_data_host::AppDataHost>,
    /// Where each clax's access record lives ([`crate::access_host`]):
    /// [`AppState::assemble`] sets the host's default (each clax's file in
    /// the home natively), which a host with its own stores replaces.
    pub access: Arc<dyn crate::access_host::AccessHost>,
    /// The app objects of the claxen whose sites this server serves
    /// ([`crate::app_access::AppSites`]): on a local daemon each clax's, its
    /// facts in the home; a clax's own server on the Worker replaces it
    /// with its object's.
    pub apps: Arc<crate::app_access::AppSites>,
    /// Each clax's lock over a change of its access, from the call to its
    /// shell object to the instance's write of the answer
    /// ([`crate::access_host::change_access`]).
    pub access_changes: Arc<clax_core::content::ArtifactLocks>,
    /// Where each artifact's site is served ([`crate::site_host`]):
    /// [`AppState::assemble`] sets [`crate::site_host::LocalSites`] (this
    /// store serves every site), which a host that serves sites from
    /// artifacts' own stores replaces.
    pub site_host: Arc<dyn crate::site_host::SiteHost>,
    /// Where each artifact's threads are held, and the instance's side of
    /// their one-time move to a store of their own
    /// ([`crate::thread_host`]): [`AppState::assemble`] sets
    /// [`crate::thread_host::LocalThreads`] (this store holds every
    /// artifact's threads, nothing moves), which a host with stores of
    /// artifacts' own replaces ([`AppState::set_thread_host`]). Every
    /// thread route holds its artifact through it
    /// (`clax_server::routes::threads::hold_threads`).
    pub threads: Arc<crate::thread_host::Threads>,
    /// The copies being sent to artifacts' own sites, one at a time per
    /// artifact ([`crate::site_host::Sends`]).
    pub site_sends: Arc<crate::site_host::Sends>,
    /// Where each clax's relay numbering is kept across a rebuild of this
    /// server ([`crate::site_host::RelayMarks`]): [`AppState::assemble`]
    /// keeps it in memory, which a host whose server is built anew over
    /// the same storage (a Durable Object's wake) replaces before it makes
    /// its [`crate::site_host::SiteSync`].
    pub relay_marks: Arc<dyn crate::site_host::RelayMarks>,
    /// The address of each clax's own stream, `{id}` its artifact's ID,
    /// when a server of each clax's own carries its stream topics
    /// (`clax_realtime::stream::Topic::clax`; the Worker's shell objects):
    /// a browser session's `/api/stream` names it in its `ready`, and the
    /// browser opens a clax's topics there. `None` (the daemon's
    /// default): this server's stream carries every topic.
    pub clax_stream: Option<&'static str>,
    /// The keys a site's visitor secrets and IDs are made with, when this
    /// server holds them and not the daemon token they come from (a
    /// clax's own server, [`crate::site_host`]); `None` makes them from
    /// [`AppState::token`] ([`AppState::visitor_keys`]).
    pub site_keys: Option<crate::site_access::VisitorKeys>,
    /// A clax's own server's way to the instance it serves its site for
    /// ([`crate::clax_link`]): the site requests it cannot answer from its
    /// copy go there. `None` on every other server.
    /// Whether this server is a clax's shell object's, which takes a
    /// browser's requests by the instance's ticket alone
    /// ([`crate::shell_gate`]); `false` everywhere else.
    pub ticket_gate: bool,
    /// The passes of the sessions [`crate::shell_gate`] let in, which its
    /// [`crate::shell_gate::recheck`] renews.
    pub held_passes: Arc<crate::shell_gate::HeldPasses>,
    /// The hosted browser sessions this server's open streams and sockets
    /// were opened with, which end when the session stops reading
    /// (`clax_realtime::session_ends`).
    pub session_ends: Arc<clax_realtime::session_ends::SessionEnds>,
    /// On a clax's own server, what it told the instance of each person's
    /// engagement on its page, and the changes waiting to be told
    /// ([`crate::engagement::Told`]), which its host takes
    /// ([`crate::engagement::Told::take`]) and sends the instance, putting
    /// back what does not arrive. Empty elsewhere.
    pub engagement_told: Arc<crate::engagement::Told>,
    /// On the instance, each person's engagement on each clax as the
    /// clax's server told it ([`crate::engagement::engaged`]), which the
    /// suggestion of where to ask reads. Empty elsewhere.
    pub engagement_heard: Arc<crate::engagement::Heard>,
    pub instance_link: Option<Arc<dyn crate::clax_link::InstanceLink>>,
    /// On a clax's own server on the Worker, the key its site's handshake
    /// states are signed with ([`crate::site_access::new_state_secret`]):
    /// random, made by its object and kept in its storage alone, so no
    /// other server, the instance included, makes or takes one. `None`
    /// elsewhere ([`AppState::state_key`]).
    pub site_state_key: Option<[u8; 32]>,
    /// On a clax's own server, how its draft requests reach the instance
    /// ([`crate::clax_link::DraftPulls`]).
    pub draft_pulls: Arc<crate::clax_link::DraftPulls>,
    /// The queue owner of each job client ([`crate::jobs_owner`]), in
    /// memory only: empty at every start.
    pub jobs_owners: Arc<crate::jobs_owner::JobsOwners>,
    /// Debug builds: whether this is the testkit's daemon, which honours
    /// the `x-clax-test-delay-ms` header (so a test can make a real route
    /// slow) and serves `GET /api/_test/audit/ctx` (`clax_server::router`).
    /// `false` in every daemon `serve` starts; the testkit's daemon sets it.
    pub test_daemon: bool,
    /// The settings routes' configuration in effect and audit hook
    /// ([`crate::settings`]).
    pub settings: Arc<crate::settings::Settings>,
    /// ClaxBot's keys and run driver seam ([`crate::bot`]); the daemon
    /// and the Worker install theirs after [`AppState::assemble`].
    pub bot: Arc<crate::bot::Bot>,
    /// The surfaces hosts registered with this daemon, and the broker
    /// their calls go through ([`crate::bot_surfaces`]): no registration
    /// at any start. The native daemon's alone: a Worker has none.
    #[cfg(not(target_arch = "wasm32"))]
    pub bot_surfaces: Arc<crate::bot_surfaces::Surfaces>,
    /// Where the instance's own feedback integration comes from
    /// ([`InstanceFeedback`]), which the host sets after
    /// [`AppState::assemble`]; [`InstanceFeedback::Own`] by default.
    pub feedback: InstanceFeedback,
    /// The page views not yet written and the day's seen set
    /// ([`crate::analytics`]); it counts, sweeps and is due only while
    /// [`AppState::hosted`] is set.
    pub analytics: Arc<crate::analytics::Analytics>,
}

/// [`AppState::sites`] without a site domain.
static LOCAL_SITES: std::sync::LazyLock<crate::host::SiteHosts> =
    std::sync::LazyLock::new(crate::host::SiteHosts::local);

impl AppState {
    /// The host-to-artifact lookup ([`crate::host::site_layer`]): hosted
    /// mode's site domain when it has one ([`crate::hosted::Hosted::sites`],
    /// its only source), else `<id>.localhost`.
    pub fn sites(&self) -> &crate::host::SiteHosts {
        self.hosted
            .as_deref()
            .and_then(|h| h.sites.as_ref())
            .unwrap_or(&LOCAL_SITES)
    }

    pub fn feedback_ctx(&self) -> FeedbackCtx {
        FeedbackCtx {
            events: self.events.clone(),
            waiters: self.feedback_waiters.clone(),
            followers: self.followers.clone(),
            browser_base: self.browser_base.clone(),
            store: self.store.clone(),
            codex: self.codex.clone(),
            hosted: self.hosted.is_some(),
            working: self.working.clone(),
            drafts: self.drafts.clone(),
            git_remotes: self.git_remotes.clone(),
            handle: clax_rt::Handle::current(),
            states: self.feedback_states.clone(),
            #[cfg(debug_assertions)]
            between: None,
        }
    }
}

/// The live side of sessions' ends (spec 2026-10-08 §14), once the store
/// committed them with their cleanup: the feedback they released reaches
/// its new targets ([`apply`]), their withdrawn questions are announced,
/// and for each ended session in `sessions` its long-polls are woken and
/// forgotten, its working records end (recorded under `audit`), and its
/// followers stop. Every route that ends sessions calls it.
pub fn sessions_ended(
    s: &AppState,
    ctx: &FeedbackCtx,
    st: &Store,
    audit: &clax_core::audit::AuditCtx,
    touched: &Touched,
    withdrawn_questions: &[String],
    sessions: &[String],
) {
    crate::views::question::announce_ids(s, st, withdrawn_questions);
    sessions_stop(ctx, st, audit, touched, sessions);
    // The linked threads' sync ends the sessions it holds on remotes for
    // them (followed remote artifacts' followers).
    s.linked.kick(None);
}

/// What a host decides about the state it serves from; [`AppState::assemble`]
/// makes the rest the same way on every host (the daemon, a Durable Object).
pub struct StateParts {
    pub store: Arc<Store>,
    pub home: Home,
    /// The owner's bearer token.
    pub token: String,
    /// Whether every request but the exempt ones needs a credential
    /// ([`AppState::require_credential`]).
    pub require_credential: bool,
    /// When the server started (the store's clock, RFC 3339).
    pub started_at: String,
    pub version: &'static str,
    pub shutdown: tokio::sync::watch::Receiver<bool>,
    pub self_base: String,
    pub browser_base: String,
    pub codex: clax_realtime::push::CodexPush,
    pub sample: Arc<clax_sample::Sampler>,
    /// The clock of working records, presence, live seats and questions.
    pub clock: Arc<dyn clax_core::working::Clock>,
    /// The timers of question polls and graces.
    pub question_sleeper: Arc<dyn clax_realtime::questions::Sleeper>,
    /// The timer of the agents' request-body gate.
    pub agent_timer: Arc<dyn crate::agent::Timer>,
    pub extension_id: String,
    pub terminal_after_s: u64,
    pub bind: std::net::IpAddr,
    pub port: u16,
    /// Hosted mode ([`crate::hosted`]); `None` for the local daemon.
    pub hosted: Option<Arc<crate::hosted::Hosted>>,
    /// The web UI the daemon serves.
    pub web: Arc<dyn clax_core::embedded::FileTree>,
    /// The origins of the app that embeds the core
    /// ([`AppState::embed`]); `None` for a daemon.
    pub embed: Option<EmbedOrigins>,
}

impl AppState {
    /// Holds artifacts' threads through `host` from now on
    /// ([`AppState::threads`], over this state's store): a server whose
    /// store is replaced after it was assembled sets its host after that.
    pub fn set_thread_host(&mut self, host: Arc<dyn crate::thread_host::ThreadHost>) {
        self.threads = Arc::new(crate::thread_host::MovingThreads::new(
            host,
            self.store.clone(),
        ));
    }

    /// The keys this server's site visitors are known by: those it holds
    /// ([`AppState::site_keys`]), else those [`AppState::token`] makes.
    pub fn visitor_keys(&self) -> crate::site_access::VisitorKeys {
        self.site_keys
            .clone()
            .unwrap_or_else(|| crate::site_access::VisitorKeys::of_token(&self.token))
    }

    /// Artifact `aid`'s own visitor keys, which the instance sends its own
    /// server ([`crate::site_access::VisitorKeys::of_clax`]).
    pub fn clax_visitor_keys(
        &self,
        aid: &clax_core::ArtifactId,
    ) -> crate::site_access::VisitorKeys {
        crate::site_access::VisitorKeys::of_clax(&self.token, aid)
    }

    /// The key this server's site handshake states are signed with: the
    /// one its object keeps ([`AppState::site_state_key`]), else the one
    /// its visitor keys make ([`crate::site_access::VisitorKeys::state_key`]).
    pub fn state_key(&self) -> [u8; 32] {
        self.site_state_key
            .unwrap_or_else(|| self.visitor_keys().state_key())
    }

    /// The state for `p`: the daemon's deadlines and caches, empty
    /// in-memory hubs, and what the store holds loaded (live pages,
    /// extension credentials, the grant index, the visibility generation).
    /// Nothing listens yet: [`AppState::start_listeners`] starts that.
    ///
    /// # Errors
    /// The store's.
    pub fn assemble(p: StateParts) -> clax_core::Result<AppState> {
        let live_ids = Arc::new(clax_realtime::live::LiveIds::load(&p.store)?);
        let ext_creds = Arc::new(crate::extension::Credentials::load_with(
            &p.store,
            p.clock.clone(),
        )?);
        // A local daemon's install grants the owner everything, once, as
        // it first starts on a home; every other grant hangs from it. The
        // owner's browser sessions then hold what their grants convey, and
        // hear of every change to the graph.
        // A hosted daemon has no owner browser sessions and writes no
        // grants: it reads neither.
        let owner_sessions = if p.hosted.is_none() {
            p.store.ensure_root_grant()?;
            let sessions = Arc::new(crate::local_trust::OwnerSessions::load(&p.store)?);
            sessions.follow(&p.store);
            sessions
        } else {
            Arc::new(crate::local_trust::OwnerSessions::new(p.store.clock()))
        };
        let grant_auth = Arc::new(crate::grant_auth::GrantAuth::load(&p.store)?);
        let vis_gen = VisGen::install(&p.store);
        let app_data = crate::app_data_host::default_host(&p.store, &p.home);
        let apps = crate::app_access::default_sites(&p.store);
        let access = crate::access_host::default_host(&p.store, &p.home, p.hosted.is_some(), &apps);
        let settings = Arc::new(crate::settings::Settings::at_start(
            &p.home,
            p.hosted.is_some(),
        ));
        // A hosted server, and the Worker always, send ClaxBot's instance
        // key only to a public https host.
        if p.hosted.is_some() || cfg!(target_arch = "wasm32") {
            p.store
                .set_base_url_policy(clax_store::bot_settings::BaseUrlPolicy::Hosted);
        }
        let threads = Arc::new(crate::thread_host::MovingThreads::new(
            Arc::new(crate::thread_host::LocalThreads) as Arc<dyn crate::thread_host::ThreadHost>,
            p.store.clone(),
        ));
        let s = AppState {
            settings,
            bot: Arc::default(),
            #[cfg(not(target_arch = "wasm32"))]
            // A daemon whose store keeps blobs keeps runs' content, and
            // withholds no operation for holding one.
            bot_surfaces: Arc::new(crate::bot_surfaces::Surfaces::new(
                p.store.clone(),
                p.question_sleeper.clone(),
                clax_bot::bot_surfaces::HubLimits {
                    content: p.store.keeps_bot_content(),
                    ..clax_bot::bot_surfaces::HubLimits::default()
                },
            )),
            feedback: InstanceFeedback::Own,
            analytics: Arc::default(),
            home: p.home,
            token: p.token,
            require_credential: p.require_credential,
            events: EventBus::new(),
            started_at: p.started_at,
            version: p.version,
            shutdown: p.shutdown,
            wrap_cache: Arc::new(WrapCache::new(crate::wrap_cache::DEFAULT_MAX_BYTES)),
            #[cfg(not(target_arch = "wasm32"))]
            net: Arc::new(crate::net::Net::default()),
            request_timeout: Duration::from_secs(30),
            publish_timeout: Duration::from_secs(120),
            gallery_boot_budget: GALLERY_BOOT_BUDGET,
            remote_deadline: REMOTE_DEADLINE,
            sse_keep_alive: Duration::from_secs(15),
            self_base: p.self_base,
            browser_base: p.browser_base,
            feedback_waiters: Arc::new(Default::default()),
            followers: Arc::new(Default::default()),
            feedback_states: Arc::new(Default::default()),
            leases_announced: Arc::new(std::sync::Mutex::new(clax_core::time::stamp(
                p.clock.now(),
            ))),
            codex: Arc::new(p.codex),
            working: Arc::new(clax_core::working::Working::new(p.clock.clone())),
            drafts: Arc::new(clax_core::drafts::Drafts::new(p.clock.clone())),
            presence: Arc::new(clax_core::presence::Presence::new(p.clock.clone())),
            rooms: Arc::new(clax_realtime::room::Rooms::default()),
            live_layers: Arc::new(clax_realtime::live_layers::LiveLayers::new(p.clock.clone())),
            sample: p.sample,
            stream: clax_realtime::stream::Hub::new(live_ids.clone()),
            seats: crate::seats::LiveSeats::new(
                crate::seats::limits_for(p.embed.is_some(), |k| std::env::var(k).ok()),
                p.clock.clone(),
            ),
            sockets: Arc::default(),
            live_ids,
            ext_creds,
            owner_sessions,
            proc_root: crate::peer_user::default_proc_root(),
            extension_id: p.extension_id,
            questions: Arc::new(Default::default()),
            question_grace: Duration::from_secs(5),
            question_sleeper: p.question_sleeper,
            discovery: Arc::new(crate::discovery_cache::DiscoveryCache::new(p.clock.clone())),
            remote_drivers: Arc::default(),
            question_clock: p.clock,
            terminal_after_s: p.terminal_after_s,
            calibration: Arc::default(),
            verify_times: Arc::default(),
            audit_wake: crate::audit::AuditWake::new(),
            journal: crate::audit::JournalStatus::off(None),
            exports: crate::exports::Exports::new(),
            call_ids: Arc::new(clax_realtime::call_ids::CallIdWait::new(
                clax_realtime::call_ids::CALL_ID_GRACE,
                clax_realtime::call_ids::CALL_ID_CAP,
            )),
            bind: p.bind,
            port: p.port,
            lan_host: None,
            grant_auth,
            agent_gate: Arc::new(crate::agent::Gate::new(p.agent_timer)),
            vis_gen,
            hosted: {
                if let Some(h) = &p.hosted {
                    p.store.set_member_caps(Some(h.member_caps));
                }
                p.hosted
            },
            test_daemon: false,
            app_data,
            access,
            apps,
            access_changes: Arc::default(),
            site_host: Arc::new(crate::site_host::LocalSites),
            threads,
            site_sends: Arc::default(),
            relay_marks: Arc::new(crate::site_host::MemoryRelayMarks::default()),
            clax_stream: None,
            site_keys: None,
            ticket_gate: false,
            held_passes: Arc::default(),
            session_ends: Arc::default(),
            engagement_told: Arc::default(),
            engagement_heard: Arc::default(),
            instance_link: None,
            site_state_key: None,
            draft_pulls: Arc::default(),
            web: p.web,
            quickstart: None,
            embed: p.embed,
            clax_app: Arc::default(),
            build: None,
            git_remotes: Arc::default(),
            linked: Arc::new(clax_realtime::linked::Linked::new(Arc::new(
                clax_realtime::questions::TokioSleeper,
            ))),
            jobs_owners: Arc::default(),
            store: p.store,
        };
        s.watch_apps();
        Ok(s)
    }

    /// Tells this server's room sockets, by `Event::SiteAccess`, when an app
    /// object it holds keeps new facts (rule 10): they are checked again.
    pub fn watch_apps(&self) {
        let events = self.events.clone();
        self.apps.on_change(Arc::new(move |aid, world| {
            events.publish(clax_core::Event::SiteAccess {
                artifact_id: aid.as_str().to_string(),
                world,
            })
        }));
    }

    /// The in-memory sweeps, due every [`clax_realtime::working::SWEEP_INTERVAL`]:
    /// stale working records, presence and idle drafts (announced), streams
    /// detached past their grace, and live seats gone idle. Live layers
    /// need none: each flush is a timer its own edit starts. On a hosted
    /// Clax, the page views' batch and the day's rollover when due
    /// ([`crate::analytics::Analytics::sweep`]). Queue leases that lapsed
    /// since the last sweep ([`AppState::announce_lapsed_leases`]). The
    /// daemon runs it on a loop; a Durable Object from its alarm.
    pub async fn sweep(&self) {
        if self.hosted.is_some()
            && self
                .analytics
                .next_due_in(self.question_clock.now())
                .is_some_and(|d| d.is_zero())
        {
            let a = self.analytics.clone();
            if let Err(e) = self.store.call(move |st| a.sweep(st)).await {
                tracing::warn!(error = %e, "writing the page views failed");
            }
        }
        clax_realtime::working::sweep_and_announce(&self.store, &self.working, &self.events).await;
        clax_realtime::presence::sweep_and_announce(&self.presence, &self.events);
        if self.instance_link.is_some() {
            self.engagement_told
                .note_told(&self.presence, self.store.now_utc());
        }
        clax_realtime::drafts::sweep_and_announce(&self.drafts, &self.events);
        self.stream.sweep();
        self.seats.sweep();
        crate::views::question::withdraw_due(self).await;
        crate::git_remotes::settle(self).await;
        self.announce_lapsed_leases().await;
        // The app objects' alarms: sockets past their session or the hard
        // limit, ended sessions forgotten.
        self.apps.ring(&*self.access).await;
    }

    /// Publishes a `report` event on its queue's topic for each report
    /// whose lease ran out since the last call ([`Store::leases_lapsed`]),
    /// as no write announces a lapse: a triage view showing it claimed
    /// learns it is open. Natively from the sweep's loop; on the Worker
    /// from the alarm, which wakes at [`Store::next_lease_lapse`].
    pub async fn announce_lapsed_leases(&self) {
        let upto = clax_core::time::stamp(self.question_clock.now());
        let after = {
            let mut mark = self
                .leases_announced
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if *mark >= upto {
                return;
            }
            std::mem::replace(&mut *mark, upto.clone())
        };
        let events = self.events.clone();
        let r = self
            .store
            .call(move |st| {
                for (qid, tid) in st.leases_lapsed(&after, &upto)? {
                    if let Some((state, members)) = st.report_change(&qid, &tid)? {
                        events.publish(clax_core::Event::Report {
                            queue_id: qid,
                            report_id: tid,
                            state,
                            members,
                        });
                    }
                }
                Ok(())
            })
            .await;
        if let Err(e) = r {
            tracing::warn!(error = %e, "announcing lapsed queue leases failed");
        }
    }

    /// Ends the sessions unseen past their idle time on a host that runs
    /// no agent processes and is never down while a client can reach it (a
    /// Durable Object, woken by each request): every live session unseen
    /// for [`Store::REMOTE_SESSION_IDLE_SECS`], counted from its last
    /// request ([`Store::reap_sessions_from`] with no resume), as the
    /// daemon's reaper ends them (`clax_server::serve::reap_idle`): the
    /// feedback they released handed on, their working records ended and
    /// their withdrawn questions announced. Returns how many ended.
    ///
    /// # Errors
    /// The store's.
    pub async fn reap_unseen(&self) -> clax_core::Result<usize> {
        let ctx = self.feedback_ctx();
        let st = self.clone();
        self.store
            .call(move |store| {
                let idle = Duration::from_secs(Store::REMOTE_SESSION_IDLE_SECS);
                let r = store.reap_sessions_from(idle, &|_| false, "")?;
                let ttl = clax_core::audit::AuditCtx::system(clax_core::audit::SystemReason::Ttl);
                clax_realtime::feedback::sessions_stop(&ctx, store, &ttl, &r.touched, &r.ended);
                crate::views::question::announce_ids(&st, store, &r.withdrawn_questions);
                Ok(r.ended.len())
            })
            .await
    }

    /// When [`AppState::reap_unseen`] next has a session to end, or `None`
    /// without a live session.
    ///
    /// # Errors
    /// The store's.
    pub async fn next_unseen(&self) -> clax_core::Result<Option<chrono::DateTime<chrono::Utc>>> {
        self.store
            .call(|st| st.sessions_next_idle(Duration::from_secs(Store::REMOTE_SESSION_IDLE_SECS)))
            .await
    }

    /// How long until [`AppState::sweep`] next has something to do (zero
    /// once it is due): the earliest of a working record lapsing, a presence
    /// report lapsing or a gone viewer dropping, a draft going idle, a
    /// detached stream's grace ending, a live seat going idle, and a
    /// question's swept grace ending
    /// ([`clax_realtime::questions::Sleeper::times_graces`]), and a git token
    /// revocation the host failed ([`crate::git_remotes::RETRY_AFTER`]), and
    /// on a hosted Clax the page views' batch or the day's rollover
    /// ([`crate::analytics::Analytics::next_due_in`]).
    /// `None` when none of them holds
    /// anything that will need it. A host whose sweeps run from a timer it
    /// sets itself (a Durable Object's alarm) sets it for then.
    pub fn next_sweep_in(&self) -> Option<Duration> {
        let now = self.question_clock.now();
        let until =
            |at: chrono::DateTime<chrono::Utc>| (at - now).to_std().unwrap_or(Duration::ZERO);
        [
            self.working.next_lapse().map(until),
            self.presence.next_change().map(until),
            self.drafts.next_idle().map(until),
            self.stream.next_drop_in(),
            self.seats.next_idle_in(),
            self.questions.next_due().map(until),
            self.git_remotes
                .due()
                .then_some(crate::git_remotes::RETRY_AFTER),
            self.hosted
                .as_ref()
                .and_then(|_| self.analytics.next_due_in(now)),
            self.apps.next_alarm_in(),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// Starts what turns the store's changes and the event bus into the
    /// streams' events: the stream hub's listener, the live seats' link to
    /// it, and the inbox, approvals, pushes and git remotes listeners. The
    /// daemon's `clax_server::start_listeners` adds the people routes' and
    /// the linked threads' sync. Returns the handles of the tasks they
    /// spawn, which run until aborted.
    pub fn start_listeners(&self) -> Vec<clax_rt::JoinHandle<()>> {
        self.stream.listen(&self.events);
        {
            let store = self.store.clone();
            self.stream.check_reads(move |reader, source| {
                crate::db_caller::reads_now(&store, reader, source)
            });
            let store = self.store.clone();
            self.stream.hide(move |aid| store.is_hidden(aid));
            // A hosted stream's gallery carries what its person reads; only
            // a hosted daemon's streams hold a scoped gallery, so a local
            // daemon never asks.
            let store = self.store.clone();
            self.stream.check_gallery(move |key, aid| {
                crate::hosted::MemberRights::gallery_reads(&store, key, aid)
            });
        }
        crate::seats::install(self);
        let mut tasks = crate::views::inbox::listen(self);
        tasks.push(crate::views::approval::listen(self));
        crate::pushes::listen(self);
        tasks.push(crate::git_remotes::listen(self));
        tasks
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::VisGen;
    use clax_core::Home;
    use clax_core::audit::AuditCtx;
    use clax_core::visibility::UNCONNECTED;
    use clax_store::Store;
    use clax_store::approvals::{Scope, Via};

    #[tokio::test]
    async fn waiting_after_a_generation_wakes_on_the_next_bump() {
        let dir = tempfile::tempdir().unwrap();
        let st = std::sync::Arc::new(Store::open(&Home::at(dir.path().join("ax"))).unwrap());
        let g = VisGen::install(&st);
        let seen = g.current();
        assert_eq!(seen, 0);
        // Already past: returns at once.
        let id = st.live_approvals(None).unwrap()[0].id.clone();
        st.revoke_approval(&AuditCtx::DAEMON, &id, None).unwrap();
        assert_eq!(g.wait_after(seen).await, 1);
        // Not yet: polled once, it waits, and a bump from elsewhere wakes it.
        let st2 = st.clone();
        let mut waiter = Box::pin(g.wait_after(1));
        assert_eq!(
            futures::FutureExt::now_or_never(&mut waiter),
            None,
            "waits for the next bump"
        );
        tokio::task::spawn_blocking(move || {
            st2.approve(
                &AuditCtx::DAEMON,
                None,
                UNCONNECTED,
                Scope::Everywhere,
                Via::Shell,
            )
            .unwrap();
        })
        .await
        .unwrap();
        assert_eq!(crate::test_util::within("the bump's wake", waiter).await, 2);
    }
}
