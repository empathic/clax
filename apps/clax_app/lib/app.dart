import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:io' as io show pid;
import 'dart:ui' show AppExitResponse;

import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';

import 'agent/ai_consent.dart';
import 'agent/author_trust.dart';
import 'agent/asked.dart';
import 'agent/stops.dart';
import 'agent/backend.dart';
import 'agent/claude_cli_backend.dart';
import 'agent/edit_result.dart';
import 'agent/inspector.dart';
import 'agent/ledger.dart';
import 'agent/loop.dart';
import 'agent/messages_api_backend.dart';
import 'agent/plan.dart';
import 'agent/progress.dart';
import 'agent/prompt.dart';
import 'agent/read_consent.dart';
import 'agent/reply_hold.dart';
import 'agent/request.dart';
import 'agent/runner.dart';
import 'agent/runner/messages_runner.dart';
import 'agent/runner/scripted_runner.dart';
import 'agent/runner/turn.dart';
import 'agent/timings.dart';
import 'agent/unfinished.dart';
import 'agent/worker.dart';
import 'bundle/doc_snapshot.dart';
import 'bundle/exporter.dart';
import 'bundle/installer.dart' show Installer, forgetDeleted, fromBundleOf;
import 'home/home_chrome.dart';
import 'home/home_host.dart';
import 'home/home_install.dart';
import 'home/home_keeper.dart';
import 'home/home_recovery.dart';
import 'home/home_route.dart';
import 'home/home_settings.dart';
import 'home/home_update.dart';
import 'bundle/lineage_store.dart';
import 'bundle/updater.dart';
import 'remote/checker.dart';
import 'remote/merge.dart';
import 'remote/models.dart' show Remote, VersionSource;
import 'remote/publisher.dart';
import 'remote/puller.dart';
import 'remote/remote_api.dart';
import 'clax/api.dart';
import 'platform/clock.dart';
import 'core/core_client.dart';
import 'core/core_host.dart';
import 'core/core_transport.dart';
import 'platform/app_notice.dart';
import 'platform/app_shortcuts.dart';
import 'platform/background_work.dart';
import 'platform/bundle_intake.dart';
import 'platform/external_links.dart';
import 'platform/bundle_key.dart';
import 'platform/connection.dart';
import 'platform/device/device_consent_dialog.dart';
import 'platform/device/device_host.dart';
import 'platform/intents.dart';
import 'platform/network_pause.dart';
import 'platform/pending_make.dart';
import 'platform/secure_key.dart';
import 'queue/client.dart' show QueueClient, QueueStateJobs;
import 'queue/effect.dart' as q show Effect, KeepAlive, Notice, NoticeKind, Paused;
import 'queue/host.dart';
import 'queue/keep_alive.dart';
import 'queue/make_hand_off.dart';
import 'queue/msg.dart' as q show Woke;
import 'queue/relay.dart';
import 'ui/render_service.dart';
import 'platform/settings_store.dart';
import 'platform/voice.dart';
import 'ui/app_icon.dart';
import 'ui/app_menu.dart';
import 'ui/user_message.dart' show logUserMessage;
import 'ui/app_inspector_permissions.dart';
import 'ui/app_screen.dart';
import 'ui/build_notices.dart';
import 'ui/build_plan.dart';
import 'ui/developer.dart';
import 'ui/bundle_sheets.dart';
import 'ui/remote/connect_sheet.dart';
import 'ui/remote/linked_app.dart';
import 'ui/remote/remote_flows.dart';
import 'ui/app_surface.dart';
import 'ui/error_screen.dart';
import 'ui/updating_cover.dart';
import 'ui/host_protocol.dart'
    show
        HostCall,
        LoadVersion,
        OpenRoute,
        OpenThread,
        Ready,
        ThreadsMsg;
import 'ui/inspector_surface.dart';
import 'ui/kit/button.dart';
import 'ui/kit/empty.dart';
import 'ui/kit/family.dart';
import 'ui/kit/verbs.dart';
import 'ui/launcher.dart';
import 'ui/mac/windows.dart';
import 'ui/licences.dart';
import 'ui/local_queue.dart';
import 'ui/make_service.dart';
import 'ui/making_screen.dart';
import 'ui/questions/questions_sheet.dart';
import 'ui/read_consent_dialog.dart';
import 'ui/inbox/inbox_split.dart';
import 'ui/settings/settings_tabs.dart';
import 'ui/settings_screen.dart';
import 'ui/shortcuts.dart' show ClaxCommand;
import 'ui/splash.dart';
import 'ui/split/sidebar_model.dart';
import 'ui/split/split_shell.dart';
import 'ui/theme.dart';

/// Everything [AppRoot] needs. `main` builds it for the platform; tests
/// give fakes.
class AppServices {
  AppServices({
    required this.core,
    required this.api,
    required this.backend,
    required this.voice,
    required this.settings,
    required this.key,
    required this.timings,
    required this.agentTimings,
    required this.surface,
    required this.installId,
    required this.supportDir,
    required this.prompts,
    this.ledger,
    this.asked,
    this.plans,
    this.inspector,
    this.readConsent,
    AiConsent? aiConsent,
    this.consentMemory,
    this.runner,
    this.clock = const SystemClock(),
    Clock? runClock,
    this.cliSupported = false,
    this.background = const NoBackgroundWork(),
    this.notice,
    this.device,
    this.bundleKey,
    this.bundleIntake,
    this.intents,
    this.shortcuts,
    this.bundleFiles,
    this.remote,
    this.heldReplies,
    this.openUrl,
    this.shippedHome,
    this.homeSettings,
    this.queue,
    this.startQueue,
    this.quitWhenIdle = false,
    PendingMake? pendingMake,
    ApiConnection? connection,
    int? pid,
  }) : pid = pid ?? io.pid,
       runClock = runClock ?? clock,
       aiConsent =
           aiConsent ?? AiConsent(required: false, settings: settings),
       pendingMake = pendingMake ?? PendingMake(),
       connection =
           connection ??
           ApiConnection(
             probe: () =>
                 canConnect(Uri.parse(MessagesApiBackend.defaultBaseUrl).host),
             clock: clock,
           );

  /// The embedded core, opened before the first frame.
  final CoreHost core;

  /// The core's client, built once over [core]'s calls.
  final ClaxApi Function(CoreCalls core) api;

  /// The backend a run uses under [AppSettings] (see [chooseBackend]).
  final AgentBackend Function(AppSettings settings, SecureKey key) backend;

  final VoiceInput voice;
  final SettingsStore settings;
  final SecureKey key;

  /// The two defended numbers, [sayUsable] and [longpressLanded], which
  /// Settings lists.
  final Timings timings;

  /// The agent's own runs ([agentNewTiming], [agentChangeTiming]), kept
  /// apart from [timings] so its recent list holds only the defended
  /// numbers.
  final Timings agentTimings;

  /// A new page surface, loading from the core's shell origin
  /// ([CoreHost.origins]).
  final AppSurface Function() surface;

  /// This install's ID, which the core finds the app session by.
  final String installId;

  /// The application support directory (the app session's `cwd`).
  final String supportDir;
  final PromptBuilder prompts;

  /// What each change published, for recovery after an exit; in memory
  /// when null.
  final ChangeLedger? ledger;

  /// What each change's open question was asked for, so a late answer
  /// runs it again after an exit; in memory when null.
  final AskedQuestions? asked;

  /// Each app's build plan, which a new app's first run makes and the
  /// worker's continue runs build; in memory when null.
  final PlanStore? plans;

  /// Renders the tool loop's drafts. Without one, every run takes the
  /// single structured call (see [usesToolLoop]).
  final Inspector? inspector;

  /// Asks the owner before the agent reads another app's documents; when
  /// null, the app asks in a dialog ([DialogReadConsent]) and keeps the
  /// "always" answers in [consentMemory].
  final AgentReadConsent? readConsent;

  /// Asks once before a make, a change or a build first sends anything to
  /// the Claude API, where it is required (iOS); by default never.
  final AiConsent aiConsent;

  /// The pairs of apps the owner let the agent read always; in memory
  /// when null.
  final ConsentMemory? consentMemory;

  /// The tool loop's runner in place of the Messages API's (a debug
  /// build's [ScriptedRunner]); used only with an [inspector]. A
  /// [ScriptedRunner] is held before each call while the runs are paused.
  final AgentRunner Function()? runner;

  /// The app's clock: its notices, makes, splash, checks and connection.
  final Clock clock;

  /// The clock of the in-app runs' budgets, their renders' limits and
  /// [ResumingTurns], so a held turn and a run's wall clock are measured
  /// alike; [clock] unless given. An integration test holds its delays, so
  /// a loaded machine's slow render is waited for rather than cut off at
  /// a run's limit.
  final Clock runClock;

  /// Whether `claude -p` can run here (`ClaudeCliBackend.supported`).
  final bool cliSupported;

  /// The foreground service and notifications of runs the person leaves.
  final BackgroundWork background;

  /// The open app's notice (Android), its Comment and Threads the way into
  /// comment mode; null where there is none, and the menu bar is the way
  /// in (macOS).
  final AppNotice? notice;

  /// The device capabilities of the apps (`notify`, `share`, `files`,
  /// `camera`, `location`), built with the app's consent dialog; without
  /// it every device call is answered `unavailable`.
  final DeviceHost Function(DeviceConsent consent)? device;

  /// The make in flight, offered again at the next launch when the app
  /// ended before it did; in memory unless given.
  final PendingMake pendingMake;

  /// Whether the Claude API can be reached: runs that cannot reach it wait
  /// for it, saying "Waiting for Claude", and go on by themselves; by
  /// default a TCP probe of the Messages API's host.
  final ApiConnection connection;

  /// The install's bundle signing key; without it apps are neither shared
  /// nor imported, and Settings shows no fingerprint.
  final BundleKey? bundleKey;

  /// The `.clax` files the person opens in Clax from outside it; none
  /// when null.
  final BundleIntake? bundleIntake;

  /// The App Intents and OS shortcuts the person runs in Clax from outside it
  /// (comment, new app, open app); none when null.
  final Intents? intents;

  /// Dynamic OS app shortcuts and home-screen pinning; none when null.
  final AppShortcuts? shortcuts;

  /// Where a shared bundle goes and an imported one comes from; the share
  /// sheet (the save panel on the Mac) and the file picker when null.
  final BundleFiles? bundleFiles;

  /// The client for hosted Clax remotes (Publish to clax.dev…, Get my
  /// apps, Get in Clax links); null shows none of them.
  final RemoteApi Function()? remote;

  /// Where the agent's held replies are kept (spec 2026-10-21-app-push-pull
  /// §5.11); `<support>/held-replies.json` when null.
  final HeldReplies? heldReplies;

  /// Opens a web address in the browser.
  final Future<bool> Function(Uri url)? openUrl;

  /// The home app the app ships, installed on the first run and shown as
  /// the home screen; without it the built-in home screen is home.
  final ShippedHome? shippedHome;

  /// The home screen's settings, read before the app started (so the
  /// home screen's first frame reads no file); read from [supportDir]
  /// there and then when null.
  final HomeSettings? homeSettings;

  /// The app's process ID, given to the core with the session.
  final int pid;

  /// The queue of makes and changes the UI shows and sends intents to;
  /// when null, the queue [startQueue] starts, else makes run in the UI
  /// isolate and changes are the feedback worker's ([LocalQueueClient]).
  final QueueClient? queue;

  /// Starts the queue's worker isolate on the core, once it is ready, with
  /// the settings and key then, the app's renders and its news; disposed
  /// when the core fails or closes. Makes then run in the worker; changes
  /// are still the feedback worker's.
  final QueueStarter? startQueue;

  /// A debug build's hook for the kill-and-resume test
  /// (integration_test/kill_resume_test.dart): the app quits, closing the
  /// core first, once the queue's worker lets the process go
  /// (`KeepAlive(false)`), so the test can open the same home.
  final bool quitWhenIdle;
}

/// Runs the app with [services], with Clax's own licence on the licences
/// page ([registerClaxLicence]). On the Mac the engine draws a view for
/// each window ([ClaxViews]): the main window's is the app, and the
/// Settings and Inbox windows show what the app gives them.
Future<void> runClaxApp(AppServices services) async {
  registerClaxLicence();
  if (hasDesktopWindowChrome) {
    final further = WindowContents();
    MacWindows.install();
    runWidget(
      ClaxViews(
        main: AppRoot(services: services, windows: further),
        further: further,
      ),
    );
  } else {
    runApp(AppRoot(services: services));
  }
}

/// The backend for [settings]: `claude -p` when the settings choose it and
/// [cliSupported], else the Messages API with the key from [key]. The CLI
/// runs in [scratch].
AgentBackend chooseBackend(
  AppSettings settings,
  SecureKey key, {
  required bool cliSupported,
  required Directory scratch,
  void Function(String line)? log,
}) {
  if (cliSupported && settings.backend == backendClaudeCli) {
    return LocatedCliBackend(configured: settings.claudePath, scratch: scratch);
  }
  return MessagesApiBackend(apiKey: key.read, log: log);
}

/// The tool loop's runner over [backend] (R§4.2, R§4.7): a
/// [MessagesApiRunner] whose turns wait out a background network cut
/// ([ResumingTurns]) on [clock], which must be the clock of the runs'
/// budgets so a held turn stops the same wall clock it is measured by.
/// With a [connection], a turn that cannot reach the API waits for it
/// ([onOffline]). [onPause] and [onResume] are called as a hold starts and
/// as its turn is sent again; a hold that a cancel ends calls no
/// [onResume], so whatever [onPause] or [onOffline] shows must also end
/// with the run.
AgentRunner toolLoopRunner(
  TurnBackend backend,
  AppPresence presence, {
  required Clock clock,
  ApiConnection? connection,
  void Function()? onPause,
  void Function()? onOffline,
  void Function()? onResume,
}) => MessagesApiRunner(
  ResumingTurns(
    backend,
    presence,
    clock: clock,
    connection: connection,
    onPause: onPause,
    onOffline: onOffline,
    onResume: onResume,
  ),
);

/// Whether a run on [backend] takes the tool loop: with an [inspector] to
/// render with, and either a [runner] override or a [backend] that takes
/// turns (the Messages API). Otherwise it takes the single structured
/// call (`claude -p`, or a debug build's scripted results).
bool usesToolLoop(
  AgentBackend backend, {
  required Inspector? inspector,
  AgentRunner Function()? runner,
}) => inspector != null && (runner != null || backend is TurnBackend);

/// What a progress event says the run is doing, for a notification or the
/// making screen: the agent's narration or the label of the tool it
/// started; null for the others.
String? progressStep(AgentProgress p) => switch (p) {
  Narration(:final text) => text,
  ToolStarted(:final label) => label,
  _ => null,
};

/// `claude -p`, found at each run ([ClaudeCliBackend.find]) from the
/// configured path, `PATH` or the usual install directories.
class LocatedCliBackend implements AgentBackend {
  LocatedCliBackend({this.configured, required this.scratch});

  final String? configured;
  final Directory scratch;

  @override
  String get name => backendClaudeCli;

  @override
  Future<EditResult> run(AgentRequest request) async {
    final exe = await ClaudeCliBackend.find(configured: configured);
    if (exe == null) {
      throw const AgentError(
        'Claude Code wasn’t found. Set its path in Settings.',
      );
    }
    return ClaudeCliBackend(executable: exe, scratch: scratch).run(request);
  }
}

/// Reads a scripted agent's answers from [json]: an array whose items are
/// edit results in the schema's shape, or `{"error": "<message>"}` (with
/// an optional `"retryable"`) for a failed run. Throws [FormatException].
List<Object> readAgentScript(String json) {
  final items = jsonDecode(json);
  if (items is! List) {
    throw const FormatException('an agent script is a JSON array');
  }
  return [
    for (final (i, item) in items.indexed)
      if (item is! Map)
        throw FormatException('item $i of the agent script is not an object')
      else if (item['error'] case final String message)
        AgentError(message, retryable: item['retryable'] == true)
      else
        _result(item.cast<String, Object?>(), i),
  ];
}

/// Reads a scripted tool loop from [json]: `{"runs": [[call, …], …]}`,
/// one list per run, each call `{"tool": "name", "input": {…},
/// "narration": "text"}` (the narration optional), for
/// [ScriptedRunner.runs]. Throws [FormatException].
List<List<ScriptedCall>> readRunnerScript(String json) {
  final j = jsonDecode(json);
  final runs = switch (j) {
    {'runs': final List<Object?> runs} => runs,
    _ => throw const FormatException('a runner script is {"runs": [...]}'),
  };
  return [
    for (final (i, run) in runs.indexed)
      if (run is! List)
        throw FormatException('run $i of the runner script is not a list')
      else
        [
          for (final (k, c) in run.indexed)
            switch (c) {
              {'tool': final String tool} => ScriptedCall(
                tool,
                switch (c['input']) {
                  null => const {},
                  final Map<Object?, Object?> m => m.cast<String, Object?>(),
                  _ => throw FormatException('call $k of run $i: bad input'),
                },
                c['narration'] as String?,
              ),
              _ => throw FormatException('call $k of run $i has no tool'),
            },
        ],
  ];
}

EditResult _result(Map<String, Object?> j, int i) {
  try {
    return EditResult.fromJson(j);
  } on FormatException {
    rethrow;
  } on Object catch (e) {
    throw FormatException('item $i of the agent script: $e');
  }
}

/// Runs the feedback worker while the core is open: started once the core
/// opens (registering the app session and recovering cut-off changes from
/// the core's threads; its calls wait in the core until it is ready), and
/// stopped when it fails or closes, since nothing answers then.
class AgentRuntime {
  AgentRuntime({
    required this._core,
    required ClaxApi api,
    required AgentLoop loop,
    required String installId,
    required int pid,
    String cwd = '',
    Future<void> Function(Duration)? delay,
    void Function(String line)? log,
    StoppedThreads? stops,
  }) : worker = FeedbackWorker(
         api: api,
         loop: loop,
         session: () async => (await api.registerAppSession(
           installId: installId,
           pid: pid,
           cwd: cwd,
         )).id,
         delay: delay,
         log: log,
         stops: stops,
       );

  final CoreHost _core;
  final FeedbackWorker worker;
  var _attached = false;
  var _started = false;

  /// Follows the core from its current state on.
  void attach() {
    if (_attached) return;
    _attached = true;
    _core.state.addListener(_on);
    _on();
  }

  void _on() {
    switch (_core.state.value) {
      case CoreOpening() || CoreReady():
        if (_started) return;
        _started = true;
        worker.start();
      case CoreFailed() || CoreClosed():
        unawaited(worker.stop());
    }
  }

  /// Stops following the core and stops the worker.
  Future<void> close() async {
    if (_attached) _core.state.removeListener(_on);
    _attached = false;
    await worker.stop();
  }
}

/// The app: the launcher once the core is open (a splash before), and the
/// error screen when the core failed to open.
///
/// - **Agent.** Each new app runs through its own [AgentLoop] whose backend
///   is a [StagedBackend] around the settings' backend, so the making screen
///   shows the run's stage, and Cancel reaches the run. The say→usable
///   timing starts on Make and stops at the new app's first `ready`.
///   Comments are run by an [AgentRuntime].
/// - **Background.** While a make or a change runs, [BackgroundRuns] keeps
///   the platform's foreground service up (Android cuts a background app's
///   network otherwise), with the run's stage as its progress text; a run
///   that ends while Clax is in the background posts "… is ready" or
///   "Couldn't …", and tapping that opens its app. A run whose network was
///   cut in the background anyway waits for Clax to return and runs again
///   ([ResumingBackend]) instead of failing. Notification permission is
///   asked for at the first Make.
/// - **Lifecycle.** Detaching (and quitting) stops the worker and closes
///   the core.
/// - **The open app's notice.** Each app screen shows [AppServices.notice]
///   while it is in front. A tap on it, or on its Comment or Threads, for
///   the app on top brings that app's screen back to the top (Comment and
///   Threads then act on it); for another app, it opens that app first,
///   which then acts. A tap before the core is open waits for it, and the
///   tap that launched Clax counts too. The comment bar's Voice is kept as
///   [AppSettings.dictateComments].
/// - **Questions.** The agent's questions come on [_stream]'s `questions`
///   topic. A new open question posts "`<title>` has a question" while Clax
///   is in the background (its tap shows the question sheet); in front it
///   is left to its own app's screen when that is on top (the shell's
///   questions sheet and a toast), told in a toast whose View shows the
///   question sheet over another app (several at once in one toast, "Clax
///   has N questions", whose View shows each in turn), and shown in the
///   question sheet
///   ([QuestionsSheet]) anywhere else: the making screen, the launcher,
///   the inbox. The inbox's questions open the sheet too. A question that
///   comes while the sheet shows another waits for it to close, and one
///   posted in the background is presented as above when Clax comes back
///   to the foreground; either is skipped if it closed meanwhile or the
///   core no longer holds it open (checked on a `resync` and before
///   either is presented). A question asked for (a notification's tap,
///   the inbox, a toast's View) takes the place of a sheet showing one
///   nobody asked for.
/// - **macOS.** The menu bar is `MainMenu.xib`'s, whose Clax commands
///   [ClaxMenuBar] enables and runs: Settings…, New App…, Import App…,
///   Inbox, Back and Home; the open app screen registers View › Comment
///   and View › Show Threads. Settings (⌘,) and the Inbox (⇧⌘I) open as
///   windows of their own ([windows]), sharing this root's services; Open
///   app in the Inbox window brings the main window forward with that app.
class AppRoot extends StatefulWidget {
  const AppRoot({super.key, required this.services, this.windows});

  final AppServices services;

  /// Where the root gives the Mac's Settings and Inbox windows their
  /// content; with none, Settings and the Inbox are screens of this
  /// window.
  final WindowContents? windows;

  @override
  State<AppRoot> createState() => _AppRootState();
}

class _AppRootState extends State<AppRoot> with WidgetsBindingObserver {
  final _nav = GlobalKey<NavigatorState>();
  final _comments = CommentsCommand();
  /// The shell's origin once the core is open; null before, and after it
  /// failed.
  final _base = ValueNotifier<Uri?>(null);

  /// Bumped when anything the home screen shows changes.
  final _revision = ValueNotifier(0);

  late final ClaxApi _api;
  late final AgentRuntime _runtime;
  StreamSubscription<WorkerEvent>? _worker;
  StreamSubscription<String>? _opened;
  StreamSubscription<void>? _pauses;

  /// Whether the paused notice is up, until Clax is back in front.
  var _pausedNotice = false;
  StreamSubscription<AppNoticeTap>? _taps;
  StreamSubscription<String>? _intents;
  StreamSubscription<ReminderTap>? _reminderTaps;
  StreamSubscription<StreamEvent>? _deletions;
  StreamSubscription<StreamEvent>? _questionEvents;

  /// Each question event and `questions` resync, for the questions sheet
  /// to read the questions again.
  final _questionChanges = StreamController<void>.broadcast();

  /// The questions already seen on the stream, each presented once if
  /// open.
  final _seenQuestions = <String>{};

  /// The questions seen open and not since closed, by ID, oldest first.
  final _openQuestions = <String, QuestionView>{};

  /// The question the sheet shows, while it shows one.
  String? _sheetQuestion;

  /// Every question the sheet has shown a card for: it shows all the open
  /// questions about [_sheetQuestion]'s app. Those queued unasked are not
  /// presented again once it closes, unless a question asked for took its
  /// place.
  Set<String> _sheetShown = const {};

  /// Whether [_sheetQuestion] was asked for (a notification, the inbox or
  /// a toast's View named it), and the sheet's route.
  bool _sheetAsked = false;
  Route<Object?>? _sheetRoute;

  /// Questions waiting for the sheet, oldest first: each `asked` (a
  /// notification, the inbox or a toast's View named it) or not (a new
  /// question, presented again by [_presentQuestion] when its turn comes).
  /// Kept while the sheet shows another or before the core is open.
  final _questionQueue = <({String qid, bool asked})>[];

  /// Questions posted as notifications while Clax was in the background,
  /// presented when it comes back to the foreground unless shown by then.
  final _backgroundQuestions = <String>{};

  /// The device capabilities, asking in a dialog over the app.
  late final DeviceHost? _device = _s.device?.call(
    DialogDeviceConsent(
      navigator: () => _nav.currentState,
      title: (aid) async => (await _api.getArtifact(aid)).artifact.title,
    ),
  );

  /// The route (`#…`) a tapped reminder asked each app to open at, until
  /// that app's page is up.
  final _routes = <String, String>{};

  /// The notice the app screens share; null without [AppServices.notice].
  late final AppNoticeSlot? _notice = switch (_s.notice) {
    final n? => AppNoticeSlot(n),
    null => null,
  };

  final _presence = AppPresence();
  late final _runs = BackgroundRuns(
    _s.background,
    foreground: () => _presence.foreground,
  );

  /// The change running on each artifact, as shown in the background.
  final _changes = <String, BackgroundRun>{};

  /// The open app pages, bottom to top.
  final _openApps = <_OpenApp>[];

  /// An app a notification asked to open (and what to do there) before
  /// the core was open.
  ({String aid, AppAction? action})? _pendingOpen;

  /// App Intents and OS shortcuts received before the core was open.
  final _pendingIntents = <AppIntent>[];

  /// The app whose page was opened last in this launch.
  String? _lastOpened;

  CoreOpen _core = const CoreOpening('opening');

  /// The core is open: opening or ready, not failed or closed.
  var _wasUp = false;
  AppSettings _settings = AppSettings();
  var _needsKey = false;

  /// [AppSettings.developer], for the [DeveloperScope] over every screen.
  final _developer = ValueNotifier(false);

  /// The queue run in this isolate, when [AppServices.queue] gives none.
  late final LocalQueueClient? _localQueue =
      _s.queue != null || _s.startQueue != null
      ? null
      : LocalQueueClient(
          makes: LocalMakes(
            _make,
            clock: _s.clock,
            pending: _s.pendingMake,
            tryNow: _s.connection.nudge,
            keepGoing: (request, key, cancelled, stage) =>
                _make(request, cancelled, stage, keepGoing: key),
            forget: (key) => unawaited(_forgetMake(key)),
          ),
          worker: _runtime.worker.events,
          cancelChange: _runtime.worker.cancelChange,
          retryChange: _runtime.worker.retry,
        );

  /// The makes and changes, which outlive their screens.
  late final QueueClient _queue = _s.queue ?? _relay ?? _localQueue!;

  /// The worker isolate's queue, over whichever host runs now, when
  /// [AppServices.startQueue] gives one.
  late final QueueRelay? _relay = _s.queue == null && _s.startQueue != null
      ? QueueRelay(
          // A change reads the app: asked here, as [_gateRun] asks for
          // the UI's own runs, before the worker isolate gets it.
          admit: (c) async =>
              await _mayRun() &&
              await _authorTrust.ensure(_nav.currentContext, c.artifactId),
        )
      : null;

  /// The queue's host while the core is up, its start in flight, its
  /// renders and whether the app can show a WebView for them.
  QueueRun? _host;
  Future<void>? _hostStarting;
  RenderService? _render;
  final _renderable = ValueNotifier(true);

  /// The background run the queue's KeepAlive holds, and the worker's
  /// OutOfTime where the platform pauses runs.
  late final QueueKeepAlive _keepAlive;

  /// The makes going on, which outlive their build views.
  late final _makes = MakeService(
    _queue,
    live: _localQueue,
    clock: _s.clock,
    onMade: _madeAway,
    onFailed: _failedAway,
    onStopped: _stoppedAway,
  );

  /// The apps' icons, kept under the support directory between launches.
  late final _icons = AppIcons(
    _api,
    store: FileIconStore(Directory('${_s.supportDir}/app-icons')),
  );

  /// The home screen's sources, for the home app and the built-in home
  /// screen, from the core's open.
  HomeHost? _homeHost;

  /// Keeps OS app shortcuts synchronized with [_homeHost]; null without
  /// [AppServices.shortcuts].
  AppShortcutsSync? _shortcutsSync;

  /// What a split window's sidebar lists, over [_homeHost], and what it
  /// has selected (kept across size classes).
  SidebarModel? _sidebar;
  final _selection = ValueNotifier<SidebarSelection>(const HomeSelected());

  /// The make whose build view the split window's detail shows, by its
  /// ID: once made, a make leaves the host's list, and its view stays
  /// selected while it follows the new app's build.
  ({String id, MakeSession session})? _paneMake;

  /// Where the app last opened in a split window's detail ([_openInPane])
  /// was aimed: at a thread (and a comment on it) or a version, with an
  /// action to take once it is up. Each such open has a new [generation],
  /// so the app opened again opens its page again there; it is forgotten
  /// once another selection shows.
  ({
    String aid,
    String? thread,
    int? version,
    String? comment,
    AppAction? action,
    int generation,
  })?
  _paneAim;
  var _paneGeneration = 0;

  /// The home screen's route, kept when the window becomes a split one or
  /// stops being one.
  final _homeRouteKey = GlobalKey();
  final _splitKey = GlobalKey<SplitShellState>();

  /// Whether the home screen was last laid out as a split window, and
  /// whether its sidebar shows (null without one).
  var _split = false;
  final _sidebarShown = ValueNotifier<bool?>(null);

  /// Undo and Reset of the home app, made with [_homeHost].
  HomeRecovery? _homeRecovery;

  /// Keeps the home app installed ([_installHome]), from the first Up.
  HomeKeeper? _homeKeeper;

  /// Whether the built-in home screen is over the home app's page.
  var _homeCovered = true;

  StreamSubscription<String>? _homeShown;

  /// Whether this launch may still end in the home app's first `shown`
  /// ([homeUsable]): not once the built-in home screen or the core's
  /// failure showed instead.
  var _launchOpen = true;

  /// What the home screen opens, over the app's navigator.
  late final _homeFlows = HomeFlows(
    contextOf: () => _nav.currentContext,
    api: _api,
    openApp: _open,
    voice: _s.voice,
    showSettings: () => unawaited(_openSettings()),
    showInbox: _showInbox,
    onOpenTarget: _openTarget,
    onOpenQuestion: _openQuestion,
    timings: _s.timings,
    handOver: _handOver,
    inspectorPermissions: [
      AgentReadPermissions(_consentMemory),
      if (_device case final d?) DevicePermissions(d),
      NetPermissions(_api),
      AiPermissions(_api),
    ],
    build: _build,
    bundles: _bundles,
    lineage: _lineages.entry,
    remote: _remoteFlows,
    showMakeInPane: _showMakeInPane,
    shortcuts: _s.shortcuts,
    renderSvgPng: defaultTargetPlatform == TargetPlatform.android
        ? renderSvgIconPng
        : null,
  );

  /// Selects make [s] in a split window, whose detail then shows its
  /// build view; false when no split window shows.
  bool _showMakeInPane(MakeSession s) {
    final sidebar = _sidebar;
    final host = _homeHost;
    if (!_split || sidebar == null || host == null) return false;
    _nav.currentState?.popUntil((r) => r.isFirst);
    _splitKey.currentState?.go(SplitPlace.home);
    sidebar.select(MakeSelected(host.makeIdOf(s)));
    return true;
  }

  /// Shows [place] as a split window's rail destination, over every
  /// screen pushed over the window; false when no split window with a
  /// rail shows.
  bool _showInShell(SplitPlace place) {
    final shell = _splitKey.currentState;
    if (!_split || shell == null || !shell.go(place)) return false;
    _nav.currentState?.popUntil((r) => r.isFirst);
    return true;
  }

  /// Shows the inbox as a split window's rail destination, or in the
  /// Mac's Inbox window, answering whether either did.
  Future<bool> _showInbox() async {
    if (_showInShell(SplitPlace.inbox)) return true;
    return widget.windows != null && await MacWindows.open('inbox');
  }

  /// Shows make [s]'s build view as the home screen's flows do: in a split
  /// window's detail, else as a route, Edit reopening the New sheet.
  void _showMaking(MakeSession s) {
    if (_homeHost == null) {
      unawaited(_nav.currentState?.push(_makingRoute(s)));
    } else {
      unawaited(_homeFlows.showMake(s));
    }
  }

  /// The actions of the home app's screen.
  final _homeActions = StreamController<AppAction>.broadcast();

  /// The app the last Make made, until its first `ready`.
  ({String aid, Map<String, Object?> extra})? _made;

  /// The app's one `/api/stream`, from the core's open to the app's
  /// end: `gallery` and `inbox` for the launcher and the inbox, and
  /// `questions`, which makes the app an owner surface for the agent's
  /// `ask` while it runs.
  ClaxStream? _stream;

  /// The topics [_stream] holds for the app's life.
  static const streamTopics = ['gallery', 'inbox', 'questions'];

  AppServices get _s => widget.services;

  late final ConsentMemory _consentMemory =
      _s.consentMemory ?? MemoryConsentMemory();

  /// Whether a run may send its requests ([AiConsent.ensure]), asked over
  /// the app's navigator; without one, only where nothing is asked.
  Future<bool> _mayRun() async {
    if (!_s.aiConsent.required) return true;
    final context = _nav.currentContext;
    if (context == null || !context.mounted) return false;
    return _s.aiConsent.ensure(context);
  }

  /// Whether the person trusts the author of app [aid]'s code, when
  /// someone else wrote it ([AuthorTrust.ensure]), asked over the app's
  /// navigator.
  late final _authorTrust = AuthorTrust(
    lineages: _lineages,
    settings: _s.settings,
    ownKey: switch (_s.bundleKey) {
      final k? => () async => (await k.existing())?.key,
      null => null,
    },
    ownAccount: switch (_remoteApi) {
      final api? => (origin, by) async {
        try {
          return isOwnAccount(await api.remotes(), origin, by);
        } on ClaxApiError {
          return false;
        }
      },
      null => null,
    },
  );

  /// [RunGate] for the worker's runs and merges: [_mayRun], then
  /// [_authorTrust]; a refused one stops its change or build as Stop does,
  /// so no recovery runs it again before the person asks.
  Future<bool> _gateRun(String aid, {required bool build}) async {
    if (await _mayRun() &&
        await _authorTrust.ensure(_nav.currentContext, aid)) {
      return true;
    }
    if (build) {
      unawaited(_runtime.worker.stopBuild(aid));
    } else {
      unawaited(_runtime.worker.cancelChange(aid));
    }
    return false;
  }

  late final AgentReadConsent _consent =
      _s.readConsent ??
      DialogReadConsent(
        navigator: () => _nav.currentState,
        memory: _consentMemory,
        waiting: _runs.needsOk,
      );

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    _selection.addListener(_forgetPaneAim);
    _api = _s.api(_s.core.calls);
    _runtime = AgentRuntime(
      core: _s.core,
      api: _api,
      loop: _loop(
        onPause: () => _stepChanges(MakeStage.paused.label),
        onOffline: () => _stepChanges(MakeStage.offline.label),
        onResume: () => _stepChanges(MakeStage.resuming.label),
      ),
      installId: _s.installId,
      pid: _s.pid,
      cwd: _s.supportDir,
      log: (l) => debugPrint('clax worker: $l'),
      stops: FileStoppedThreads(File('${_s.supportDir}/stopped.json')),
    );
    // Made before the core's first state (a failed core ends its run)
    // and before _pauses: the worker hears a stop first, then the app's
    // own runs pause.
    _keepAlive = QueueKeepAlive(
      _runs,
      _s.background,
      tell: (news) => _host?.tell(news),
      title: 'Making your apps',
      step: MakeStage.starting.label,
    );
    _onState();
    _s.core.state.addListener(_onState);
    _worker = _runtime.worker.events.listen(_onWorker);
    _builds = _runtime.worker.builds.listen(_buildNotices.onBuild);
    _queueMakes?.start();
    _runtime.attach();
    _opened = _s.background.opened.listen(_onNews);
    if (_s.background.pausesRuns) {
      _pauses = _s.background.stopped.listen((_) => unawaited(_pauseRuns()));
    }
    unawaited(
      _s.background.launchArtifact().then((aid) {
        if (aid != null && mounted) _onNews(aid);
      }),
    );
    if (_s.notice case final notice?) {
      // A notice a process that died with an app in front left behind.
      unawaited(notice.clear());
      _taps = notice.taps.listen(_onNoticeTap);
      unawaited(
        notice.launchTap().then((tap) {
          if (tap != null && mounted) _onNoticeTap(tap);
        }),
      );
    }
    if (_s.intents case final intents?) {
      _intents = intents.intents.listen(_onIntent);
      unawaited(
        intents.initial().then((names) {
          if (!mounted) return;
          names.forEach(_onIntent);
        }),
      );
    }
    if (_device case final d?) {
      _reminderTaps = d.taps.listen(_onReminderTap);
      unawaited(d.start());
    }
    unawaited(_loadSettings());
    if (widget.windows case final w?) {
      w.set('settings', (_) => _window(_settingsWindow()));
      w.set('inbox', (_) => _window(_inboxWindow()));
    }
  }

  /// [home] as a further window's app, in the app's themes, under the same
  /// Developer switch and pointer as the main window.
  Widget _window(Widget home) => DeveloperScope(
    notifier: _developer,
    child: ClaxPointerScope(
      child: MaterialApp(
        title: 'Clax',
        debugShowCheckedModeBanner: false,
        theme: claxTheme(Brightness.light, defaultTargetPlatform),
        darkTheme: claxTheme(Brightness.dark, defaultTargetPlatform),
        highContrastTheme: claxTheme(
          Brightness.light,
          defaultTargetPlatform,
          highContrast: true,
        ),
        highContrastDarkTheme: claxTheme(
          Brightness.dark,
          defaultTargetPlatform,
          highContrast: true,
        ),
        home: home,
      ),
    ),
  );

  /// The Settings window: its tabs, General first; the main window reads
  /// the settings again as each is saved and once it closes.
  Widget _settingsWindow() => SettingsTabs(
    tab: SettingsTab.general,
    screen: (tab) => _settingsScreen(tab: tab),
    onClosed: () => unawaited(_loadSettings()),
  );

  /// The Inbox window, once the home screen's host (its stream and icons)
  /// is up; the unread count is read again when it closes.
  Widget _inboxWindow() => ListenableBuilder(
    listenable: _revision,
    builder: (context, _) {
      final host = _homeHost;
      if (host == null) {
        return ClaxSplash(key: const ValueKey('splash'), clock: _s.clock);
      }
      return InboxSplit(
        api: _api,
        stream: host.stream,
        voice: _s.voice,
        icons: host.icons,
        autoDictate: _settings.dictateComments,
        toolbar: true,
        linked: _checker?.status,
        linkedApps: _linkedHooks,
        onOpenApp: _openFromWindow,
        onOpenQuestion: (qid) {
          unawaited(MacWindows.open('main'));
          _openQuestion(qid);
        },
        onClosed: () => unawaited(host.loadUnread()),
      );
    },
  );

  /// Opens app [aid] in the main window, brought forward, from another
  /// window.
  void _openFromWindow(
    String aid, {
    String? thread,
    int? version,
    String? comment,
  }) {
    unawaited(MacWindows.open('main'));
    _openTarget(aid, thread: thread, version: version, comment: comment);
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    _developer.dispose();
    unawaited(_worker?.cancel());
    unawaited(_builds?.cancel());
    _queueMakes?.dispose();
    _buildNotices.dispose();
    unawaited(_opened?.cancel());
    unawaited(_pauses?.cancel());
    unawaited(_taps?.cancel());
    unawaited(_intents?.cancel());
    unawaited(_reminderTaps?.cancel());
    unawaited(_deletions?.cancel());
    unawaited(_questionEvents?.cancel());
    unawaited(_lineageDeletions?.cancel());
    unawaited(_replyDeletions?.cancel());
    unawaited(_publishes?.cancel());
    unawaited(_publishEnds?.cancel());
    unawaited(_intake?.cancel());
    unawaited(_questionChanges.close());
    for (final o in _openApps) {
      unawaited(o.actions.close());
    }
    _makes.dispose();
    _localQueue?.dispose();
    _stopQueue();
    _relay?.dispose();
    _render?.dispose();
    _renderable.dispose();
    unawaited(_runtime.close());
    _sidebar?.dispose();
    _selection.removeListener(_forgetPaneAim);
    _selection.dispose();
    _sidebarShown.dispose();
    _shortcutsSync?.dispose();
    _homeHost?.dispose();
    _homeRecovery?.dispose();
    _homeKeeper?.dispose();
    unawaited(_homeShown?.cancel());
    unawaited(_homeActions.close());
    unawaited(_stream?.close());
    if (_s.inspector case final WebViewInspector i) i.dispose();
    _keepAlive.dispose();
    _runs.dispose();
    _comments.dispose();
    _s.core.state.removeListener(_onState);
    _base.dispose();
    _revision.dispose();
    super.dispose();
  }

  /// The shell's origin, for the pages a run renders.
  Uri _currentBase() =>
      _base.value ??
      (throw const ClaxApiError(
        status: 0,
        code: ClaxApiError.unreachable,
        message: 'core_failed: the core is not open',
        body: {'reason': 'core_failed'},
      ));

  late final _asked = _s.asked ?? MemoryAskedQuestions();
  late final _plans = _s.plans ?? PlanStore();
  late final _unfinished = FileUnfinishedChanges(
    File('${_s.supportDir}/unfinished.json'),
  );

  /// The plans and the worker's builds, for the build view, the Working
  /// chip, the launcher and the inspector.
  late final _build = BuildLink(
    plans: _plans,
    control: WorkerBuildControl(_runtime.worker),
  );
  StreamSubscription<BuildState>? _builds;

  /// The plan of each make the worker isolate's queue finishes, handed to
  /// [_plans] and the worker's build, as [_make] hands its own.
  late final MakeHandOff? _queueMakes = _relay == null
      ? null
      : MakeHandOff(
          queue: _queue,
          plans: _plans,
          readJob: (id) async {
            final t = CoreTransport(_s.core.calls);
            try {
              return await readJobOver(t, id);
            } finally {
              t.close();
            }
          },
          startBuild: _runtime.worker.startBuild,
          model: () => _settings.model,
          ledger: MakeHandOffLedger(
            file: File('${_s.supportDir}/queue-makes.json'),
          ),
          log: (l) => debugPrint('clax make: $l'),
        );

  /// Each going build, shown as a background run.
  late final _buildNotices = BuildNotices(
    runs: _runs,
    plans: _plans,
    clock: _s.clock,
    title: _titleOf,
    verbs: () => _verbs,
  );

  /// The window's form and the pointer in use, as the root last reported
  /// them ([HomeChromeReport]); the home app hears it through `chrome()`.
  HomeChrome _chrome = (
    platform: switch (defaultTargetPlatform) {
      TargetPlatform.macOS => 'macos',
      TargetPlatform.iOS => 'ios',
      _ => 'android',
    },
    form: 'phone',
    toolbar: false,
    pointer: defaultTargetPlatform == TargetPlatform.macOS ? 'mouse' : 'touch',
  );

  /// The words for pointing in notifications: those of the pointer in use.
  ClaxVerbs get _verbs =>
      _chrome.pointer == 'mouse' ? ClaxVerbs.mouse : ClaxVerbs.touch;

  void _onChrome(HomeChrome c) {
    _chrome = c;
    _homeHost?.setChrome(c);
  }

  /// The lineages of shared and installed apps, and the update
  /// snapshots, in the support directory.
  late final _lineages = LineageStore(Directory(_s.supportDir));
  late final _snapshots = DocSnapshots(_api, Directory(_s.supportDir));

  /// The updater, where an inspector can check an update.
  late final Updater? _updater = switch (_s.inspector) {
    final inspector? => Updater(
      api: _api,
      store: _lineages,
      inspector: inspector,
      baseUrl: _currentBase,
      snapshots: _snapshots,
      busy: _changing,
      hold: <T>(aid, body) => _runtime.worker.hold(aid, body),
      ensureSession: () => _api.registerAppSession(
        installId: _s.installId,
        pid: _s.pid,
        cwd: _s.supportDir,
      ),
      relink: _remoteApi?.link,
      log: (l) => debugPrint('clax bundles: $l'),
    ),
    null => null,
  };

  /// The apps an update runs on ([Updater.updating]).
  late final ValueNotifier<Set<String>> _updating =
      _updater?.updating ?? ValueNotifier(const {});

  /// Sharing and opening apps as `.clax` files; null without a key.
  late final BundleFlows? _bundles = switch (_s.bundleKey) {
    final key? => BundleFlows(
      exporter: Exporter(api: _api, store: _lineages, key: key),
      installer: Installer(
        api: _api,
        store: _lineages,
        key: key,
        log: (l) => debugPrint('clax bundles: $l'),
      ),
      updater: _updater,
      files:
          _s.bundleFiles ??
          PluginBundleFiles(
            toFile: defaultTargetPlatform == TargetPlatform.macOS,
          ),
      settings: _s.settings,
      open: _open,
      toFile: defaultTargetPlatform == TargetPlatform.macOS,
      merger: () => _remoteFlows?.merger ?? _localMerger,
      tellOwner: (aid, version, reason) async =>
          _remoteFlows?.tellOwner(aid, version, reason),
      publishTo: () async {
        final api = _remoteApi;
        if (api == null) return null;
        try {
          return (await api.remotes()).where((r) => r.connected).firstOrNull?.name;
        } on ClaxApiError {
          return null;
        }
      },
      publishFork: (context, aid, svg) async =>
          _remoteFlows?.publish(context, aid, svg: svg),
    ),
    null => null,
  };

  /// Combines versions with Claude (spec 2026-10-21-app-push-pull §5.7,
  /// §5.10) for [publisher]'s linked apps, or, without one, for apps
  /// installed from `.clax` files only; null where nothing checks an
  /// update.
  Merger? _merging(Publisher? publisher) => switch (_updater) {
    final u? => Merger(
      api: _api,
      store: _lineages,
      updater: u,
      publisher: publisher,
      run: _merge,
      available: () =>
          !_needsKey &&
          usesToolLoop(
            _s.backend(_settings, _s.key),
            inspector: _s.inspector,
            runner: _s.runner,
          ),
      log: (l) => debugPrint('clax merge: $l'),
    ),
    null => null,
  };

  late final Merger? _localMerger = _merging(null);

  /// The agent's merge, as the app's session, its pauses unannounced,
  /// once the person trusts [source]'s author ([AuthorTrust.ensureSource]);
  /// refused, it ends cancelled with nothing sent.
  Future<MergeResult> _merge(
    String aid, {
    required Map<String, Uint8List> mine,
    required Map<String, Uint8List> theirs,
    required Map<String, Uint8List> base,
    required String from,
    required Map<String, Object?>? theirsCapabilities,
    required VersionSource source,
    Future<void>? cancelled,
  }) async {
    final String title;
    try {
      title = (await _api.getArtifact(aid)).artifact.title;
    } on ClaxApiError catch (e) {
      debugPrint('clax merge: $aid could not be read: ${e.message}');
      return const MergeFailed('the app couldn’t be read here.');
    }
    if (!await _authorTrust.ensureSource(
      _nav.currentContext,
      aid,
      source,
      title: title,
    )) {
      return const MergeFailed('Claude didn’t run.', cancelled: true);
    }
    return _loop(onPause: () {}, onOffline: () {}, onResume: () {}).merge(
      aid,
      mine: mine,
      theirs: theirs,
      base: base,
      from: from,
      theirsCapabilities: theirsCapabilities,
      session: _runtime.worker.sessionId,
      cancelled: cancelled,
    );
  }
  /// Publishing apps to hosted Clax and getting them from it; null
  /// without a key or a remote client.
  late final RemoteFlows? _remoteFlows = switch ((_bundles, _remoteApi)) {
    (final b?, final api?) => () {
      final publisher = Publisher(
        remote: api,
        exporter: b.exporter,
        store: _lineages,
        clock: _s.clock,
        authorName: () async => (await _s.settings.load()).authorName,
        log: (l) => debugPrint('clax remote: $l'),
      );
      return RemoteFlows(
        remote: api,
        publisher: publisher,
        merger: _merging(publisher),
        puller: Puller(
          remote: api,
          installer: b.installer,
          store: _lineages,
          installId: () => ensureInstallId(_s.settings),
          log: (l) => debugPrint('clax remote: $l'),
        ),
        exporter: b.exporter,
        store: _lineages,
        open: _open,
        bundles: b,
        openUrl: _s.openUrl,
        connect: _connect,
        unlinked: (aid) {
          unawaited(_runtime.worker.dropReplies(aid));
          unawaited(_checker?.checkNow(aid));
        },
      );
    }(),
    _ => null,
  };

  /// Checks linked apps against their public copies; null without remote
  /// flows.
  late final LinkedChecker? _checker = switch ((_remoteFlows, _remoteApi)) {
    (final flows?, final api?) => LinkedChecker(
      api: api,
      store: _lineages,
      clock: _s.clock,
      links: flows.publisher.links,
      live: liveFrom(_api),
      fetchUpdate: (link) => flows.puller.pull(
        Uri.parse(link.url),
        // An automatic update never installs a new app.
        confirm: (_) async => false,
      ),
      runUpdate: switch (_updater) {
        final u? => (aid, opened) =>
            u.update(aid, opened.bundle, origin: opened.origin),
        null => null,
      },
      log: (l) => debugPrint('clax remote: $l'),
    ),
    _ => null,
  };

  /// The agent's replies on linked apps' threads, held until the version
  /// they tell of is public (spec 2026-10-21-app-push-pull §5.11), kept in
  /// `<support>/held-replies.json`. Without remote flows nothing is held.
  late final ReplyHold _replies = ReplyHold(
    _api,
    publicVersion: _remoteFlows == null ? null : _publicVersion,
    publishVersion: _remoteFlows == null ? null : _publishVersion,
    store:
        _s.heldReplies ??
        FileHeldReplies(File('${_s.supportDir}/held-replies.json')),
    log: (l) => debugPrint('clax replies: $l'),
  );

  /// Counts every version as public: an app this device does not publish.
  static const _everyVersion = 1 << 31;

  /// The local version app [aid]'s public copy is at: the last this device
  /// published there. An app this device does not publish (not linked, or
  /// linked as a recipient) holds no reply, as if every version were
  /// public; an author's app it never published holds every reply.
  Future<int?> _publicVersion(String aid) async {
    final link = (await _lineages.entry(aid))?.link;
    if (link == null || !link.isAuthor) return _everyVersion;
    return link.published.lastOrNull;
  }

  /// Publishes local [version] of [aid] for Publish vN and reply: null
  /// once it is public, else why not. It answers as soon as the publish
  /// waits for a connection ([Publisher.publishOrWait]); that publish goes
  /// on, and the release that follows it runs from [Publisher.published].
  /// It waits only on the publisher, never on the hold.
  Future<String?> _publishVersion(
    String aid,
    int version,
    List<String> addresses,
  ) async {
    final flows = _remoteFlows;
    if (flows == null) return 'Clax can’t publish this app here.';
    // The push names no threads: the version's own addresses list them.
    if (addresses.isNotEmpty) {
      debugPrint('clax replies: v$version of $aid answers $addresses');
    }
    final out = await flows.publisher.publishOrWait(aid, version: version);
    if (out is! Published) debugPrint('clax replies: v$version: $out');
    return _whyNotPublic(aid, version, out);
  }

  /// Why local [version] of [aid] is not public after a publish that came
  /// to [out] (null: it waits for a connection), in a sentence; null once
  /// it is.
  Future<String?> _whyNotPublic(
    String aid,
    int version,
    PublishOutcome? out,
  ) async {
    if (out is Published) return null;
    final origin = (await _lineages.entry(aid))?.link?.remoteOrigin;
    final host = origin == null ? 'clax.dev' : Uri.parse(origin).host;
    return switch (out) {
      Published() => null,
      null =>
        'Couldn’t reach $host. Clax publishes v$version when it can, and '
            'Claude’s reply goes out then.',
      Moved(:final remoteVersion) =>
        'v$version wasn’t published: the public copy changed on $host '
            'since this device published it (it is at v$remoteVersion).',
      Refused(:final message) => message,
    };
  }

  /// The last publish of each app that ended refused or moved: its
  /// version and why, until a later publish of the app lands.
  final _notPublished = <String, (int, String)>{};

  /// Each publish as it ends, for [_notPublished].
  StreamSubscription<PublishEnded>? _publishEnds;

  /// After every publish that lands: the replies held for it go out, and
  /// the app's status is read again.
  StreamSubscription<PublishedVersion>? _publishes;

  /// After a change of [aid] lands as [version]: published by itself when
  /// its link says Automatically, then checked against its copy.
  Future<void> _afterLanding(String aid, int version) async {
    final flows = _remoteFlows;
    if (flows == null) return;
    final out = await flows.publisher.autoPublish(aid, version);
    switch (out) {
      case Refused(:final message):
        debugPrint('clax remote: v$version of $aid was not published: $message');
      case Moved(:final remoteVersion):
        debugPrint(
          'clax remote: v$version of $aid was not published: the copy is at '
          'v$remoteVersion',
        );
      case Published() || null:
        break;
    }
    await _checker?.checkNow(aid);
  }

  /// The linked app's hooks for its screen; null without remote flows.
  late final LinkedAppHooks? _linkedHooks = switch ((_remoteFlows, _checker)) {
    (final flows?, final checker?) => LinkedAppHooks(
      status: checker.status,
      lineage: _lineages.entry,
      opened: checker.onOpen,
      publish: (context, aid, version) async {
        await flows.publish(context, aid, version: version);
        await checker.checkNow(aid);
      },
      update: _offerLinkedUpdate,
      diverged: (context, aid) async {
        await flows.diverged(context, aid);
        await checker.checkNow(aid);
      },
      heldReply: (aid, tid) async => (await _runtime.worker.heldReplies(
        aid,
      )).where((h) => h.threadId == tid).firstOrNull?.version,
      heldNote: (aid, version) async => switch (_notPublished[aid]) {
        (final v, final why) when v == version => why,
        _ => null,
      },
      publishAndReply: (aid, tid, version) async {
        final r = await _runtime.worker.publishAndReply(
          aid,
          tid,
          'Made this change in version $version.',
          version: version,
        );
        if (r.notPublic case final why?) return why;
        if (r.failed.isNotEmpty) {
          return 'v$version is public, but Claude’s reply wasn’t posted yet. '
              'Clax tries again after the next publish.';
        }
        return null;
      },
    ),
    _ => null,
  };

  /// The update waiting for linked app [aid] ([RemoteFlows.update]), then
  /// its status read again.
  Future<void> _offerLinkedUpdate(BuildContext context, String aid) async {
    await _remoteFlows?.update(context, aid);
    await _checker?.checkNow(aid);
  }

  /// The client for hosted Clax remotes, made once.
  late final RemoteApi? _remoteApi = _s.remote?.call();

  /// Signs this device in to clax.dev: the connect sheet, its page in a
  /// browser session over the app where the platform has one. Answers the
  /// connected remote, or null.
  Future<Remote?> _connect(BuildContext context) async {
    final api = _remoteApi;
    if (api == null) return null;
    const links = ExternalLinks();
    final device = await links.deviceName() ?? _deviceWord;
    if (!context.mounted) return null;
    final r = await showConnectSheet(
      context,
      api,
      clock: _s.clock,
      device: device,
      openAuth: links.openAuth,
      closeAuth: links.closeAuth,
    );
    // Apps linked there before a disconnect are linked again, and their
    // bundles still waiting go up.
    final flows = _remoteFlows;
    if (r != null && flows != null) {
      await flows.publisher.links.relinkAll(r);
      unawaited(flows.publisher.resume());
    }
    return r;
  }

  /// What the connect sheet calls this device when the platform does not
  /// name it.
  static String get _deviceWord => switch (defaultTargetPlatform) {
    TargetPlatform.iOS => 'iPhone',
    TargetPlatform.macOS => 'Mac',
    _ => 'Android',
  };
  StreamSubscription<StreamEvent>? _lineageDeletions;
  StreamSubscription<StreamEvent>? _replyDeletions;
  StreamSubscription<BundleIntakeEvent>? _intake;

  /// The opened bundles' sheets, one after another.
  Future<void> _bundleQueue = Future.value();
  var _bundlesStarted = false;

  /// Whether the agent is changing or building app [aid], so an update
  /// waits.
  bool _changing(String aid) =>
      _changes.containsKey(aid) || buildGoing(_runtime.worker.buildOf(aid));

  /// Runs [show] with the screen up at the time, after the sheets before
  /// it.
  void _bundleSheet(Future<void> Function(BuildContext context) show) {
    _bundleQueue = _bundleQueue.then((_) async {
      final context = _nav.currentContext;
      if (context == null || !context.mounted) return;
      try {
        await show(context);
      } on Object catch (e) {
        debugPrint('clax bundles: $e');
      }
    });
  }

  /// Once the core is open: forgets deleted apps' lineages (as
  /// [_stream]'s `gallery` says), puts back updates an exit interrupted
  /// (telling the person once each), says when the lineage file was
  /// unreadable, and takes the files and Get in Clax links opened in Clax.
  void _startBundles() {
    if (_bundlesStarted) return;
    _bundlesStarted = true;
    _lineageDeletions = forgetDeleted(
      _stream!.events,
      _lineages,
      snapshots: _snapshots,
    );
    _lineageDeletions!.onError((Object _) {});
    _replyDeletions = _stream!.events
        .where((e) => e.topic == 'gallery' && e.type == 'artifact_deleted')
        .listen((e) {
          if (e.data['artifact_id'] case final String aid) {
            unawaited(_runtime.worker.dropReplies(aid));
          }
        }, onError: (Object _) {});
    if (_remoteFlows case final flows?) {
      _publishes = flows.publisher.published.listen((p) {
        unawaited(
          _runtime.worker.releaseReplies(p.aid, publicVersion: p.version),
        );
        unawaited(_checker?.checkNow(p.aid));
      });
      _publishEnds = flows.publisher.ended.listen((e) async {
        if (e.outcome is Published) {
          _notPublished.remove(e.aid);
          return;
        }
        final why = await _whyNotPublic(e.aid, e.version, e.outcome);
        if (why != null) _notPublished[e.aid] = (e.version, why);
      });
    }
    unawaited(_checker?.onForeground());
    unawaited(_recoverBundles().then((_) => _keepHome()));
    final bundles = _bundles;
    final intake = _s.bundleIntake;
    if (bundles != null && intake != null) {
      final ownCopy =
          defaultTargetPlatform == TargetPlatform.android ||
          defaultTargetPlatform == TargetPlatform.iOS;
      _intake = intake.opened.listen(
        (o) => _bundleSheet((context) async {
          if (o.url case final url?) {
            final remote = _remoteFlows;
            if (remote == null) {
              debugPrint('clax bundles: no remote client for $url');
              return;
            }
            await remote.getLink(context, url);
            return;
          }
          await bundles.openFile(
            context,
            path: o.path,
            refused: o.refused,
            // Android and iOS hand over Clax's own copy; a Mac file is
            // the person's.
            delete: ownCopy,
          );
        }),
      );
    }
  }

  /// Keeps the shipped home app installed ([ensureHomeApp], through a
  /// [HomeKeeper]: tried again with backoff after a failure, at each Up,
  /// and when the home app is deleted), after the installs a crash cut
  /// short are cleared away; the home screen then switches to it. After
  /// the first install that lands, brings it to the shipped release
  /// ([updateHomeApp]), asking first when the person changed it.
  void _keepHome() {
    final shipped = _s.shippedHome;
    final host = _homeHost;
    final stream = _stream;
    if (shipped == null || host == null || _homeKeeper != null || !mounted) {
      return;
    }
    final installer = Installer(
      api: _api,
      store: _lineages,
      key: homeInstallKey(),
      log: (l) => debugPrint('clax home: $l'),
    );
    var updated = false;
    final keeper = _homeKeeper = HomeKeeper(
      settings: host.settings,
      events: stream?.events,
      install: () => ensureHomeApp(
        host.settings,
        installer,
        _api,
        shipped: shipped,
        installing: host.installing,
      ),
      changed: () {
        if (mounted) host.settingsChanged();
      },
      onInstalled: () {
        if (updated) return;
        updated = true;
        unawaited(_updateHome(host, installer, shipped));
      },
      log: (l) => debugPrint('clax home: $l'),
    );
    unawaited(keeper.ensure());
  }

  Future<void> _updateHome(
    HomeHost host,
    Installer installer,
    ShippedHome shipped,
  ) async {
    final updater = _updater;
    if (updater == null) return;
    try {
      await updateHomeApp(
        host.settings,
        installer,
        shipped: shipped,
        update: updater.update,
        ask: (opened) {
          final c = Completer<UpdateChoice?>();
          _bundleSheet(
            (context) async => c.complete(await askHomeUpdate(context, opened)),
          );
          // No screen to ask on, or the sheet failed: no answer.
          _bundleQueue.whenComplete(() {
            if (!c.isCompleted) c.complete(null);
          });
          return c.future;
        },
      );
    } on Object catch (e) {
      debugPrint('clax home: $e');
    }
  }

  Future<void> _recoverBundles() async {
    try {
      await _lineages.all();
      if (_lineages.damaged) {
        _bundleSheet(
          (context) => showBundleSheet<bool>(
            context,
            const BundleNoticeSheet(
              title: 'Shared apps',
              message:
                  'Clax couldn’t read which apps you shared or installed '
                  'from files. A later file of one of them installs as a '
                  'separate app.',
            ),
          ),
        );
      }
    } on Object catch (e) {
      debugPrint('clax bundles: $e');
    }
    try {
      await _bundles?.installer.recoverInstalls();
    } on Object catch (e) {
      debugPrint('clax bundles: $e');
    }
    // Bundles a publish left on their way go up in the background.
    if (_remoteFlows case final r?) unawaited(r.publisher.resume());
    final List<RecoveredUpdate> back;
    try {
      back = await _updater?.recoverInterrupted() ?? const [];
    } on Object catch (e) {
      debugPrint('clax bundles: $e');
      return;
    }
    for (final r in back) {
      final u = _updater!;
      if (!r.restored) {
        _bundleSheet((context) async {
          final restore = await showBundleSheet<bool>(
            context,
            KeptUpdateSheet(title: r.title),
          );
          if (restore == true) {
            await u.restoreKept(r.aid);
          } else if (restore == false) {
            await u.discardKept(r.aid);
          }
        });
        continue;
      }
      _bundleSheet(
        (context) => showBundleSheet<bool>(
          context,
          BundleNoticeSheet(
            title: r.title,
            message:
                "${r.title}'s update was interrupted; it is back on "
                'v${r.backOn} with your data as it was.',
          ),
        ),
      );
    }
  }

  /// A loop whose runs follow the settings at their start: the tool loop
  /// when [usesToolLoop], else the single call, each waiting out a
  /// background network cut ([onPause], [onResume]) or a lost connection
  /// ([onOffline], [onResume]). A single call's backend goes through [wrap]
  /// (the making screen's stages).
  AgentLoop _loop({
    required void Function() onPause,
    required void Function() onOffline,
    required void Function() onResume,
    AgentBackend Function(AgentBackend backend)? wrap,
  }) {
    AgentBackend backend() => _s.backend(_settings, _s.key);
    bool tools(AgentBackend b) =>
        usesToolLoop(b, inspector: _s.inspector, runner: _s.runner);
    return AgentLoop(
      api: _api,
      prompts: _s.prompts,
      model: () => _settings.model,
      timings: _s.agentTimings,
      ledger: _s.ledger,
      asked: _asked,
      plans: _plans,
      unfinished: _unfinished,
      inspector: _s.inspector,
      baseUrl: _currentBase,
      readConsent: _consent,
      clock: _s.runClock,
      fromBundle: fromBundleOf(_lineages),
      replies: _replies,
      gate: _gateRun,
      singleCall: () {
        final b = backend();
        if (tools(b)) return null;
        final resuming = ResumingBackend(
          b,
          _presence,
          connection: _s.connection,
          onPause: onPause,
          onOffline: onOffline,
          onResume: onResume,
        );
        return wrap == null ? resuming : wrap(resuming);
      },
      runner: () {
        final scripted = _s.runner?.call();
        // A scripted run waits out a pause before its next call, as
        // ResumingTurns holds a model's turn.
        if (scripted is ScriptedRunner) scripted.hold = _heldWhilePaused;
        return scripted ??
            toolLoopRunner(
              backend() as TurnBackend,
              _presence,
              clock: _s.runClock,
              connection: _s.connection,
              onPause: onPause,
              onOffline: onOffline,
              onResume: onResume,
            );
      },
      log: (l) => debugPrint('clax agent: $l'),
    );
  }

  /// Completes at once, or, while the runs are paused
  /// ([AppPresence.pause]), when Clax is back in front.
  Future<void> _heldWhilePaused() =>
      _presence.paused ? _presence.whenForeground : Future.value();

  void _onState() {
    final s = _core = _s.core.state.value;
    switch (s) {
      case CoreOpening() || CoreReady():
        // Once: the core opens one time, and its calls wait in it.
        if (_wasUp) break;
        _wasUp = true;
        final base = _base.value = Uri.parse(_s.core.origins.shell);
        if (_s.inspector case final WebViewInspector inspector) {
          unawaited(inspector.warm(base));
        }
        if (_stream == null) {
          final stream = _stream = _api.stream();
          // The core's stream reconnects by itself.
          unawaited(stream.subscribe(streamTopics).catchError((Object _) {}));
          // A deleted app's reminders stop and its device answers go.
          _deletions = stream.events.listen((e) {
            final aid = e.data['artifact_id'];
            if (e.type == 'artifact_deleted' && aid is String) {
              unawaited(_device?.forget(aid));
            }
          });
          _questionEvents = stream.events.listen(_onQuestionEvent);
          _homeHost = HomeHost(
            api: _api,
            stream: stream,
            makes: _makes,
            builds: _build,
            settings:
                _s.homeSettings ??
                HomeSettings.loadSync(Directory(_s.supportDir)),
            actions: _homeFlows,
            icons: _icons,
            offersGetApps: _remoteFlows != null,
            needsKey: _needsKey,
            linked: _checker?.status,
          );
          _homeFlows.host = _homeHost!..setChrome(_chrome);
          if (_s.shortcuts case final shortcuts?) {
            _shortcutsSync = AppShortcutsSync(
              host: _homeHost!,
              shortcuts: shortcuts,
              stream: stream,
              includeIcons: defaultTargetPlatform == TargetPlatform.android,
              renderSvgPng: renderSvgIconPng,
            );
          }
          _sidebar = SidebarModel(
            host: _homeHost!,
            selected: _selection,
            keeps: (s) => s is MakeSelected && s.id == _paneMake?.id,
          );
          _watchHome(_homeHost!);
          _homeRecovery = HomeRecovery(
            api: _api,
            installer: Installer(
              api: _api,
              store: _lineages,
              key: homeInstallKey(),
              log: (l) => debugPrint('clax home: $l'),
            ),
            settings: _homeHost!.settings,
            shipped: _s.shippedHome,
            ensureSession: () => _api.registerAppSession(
              installId: _s.installId,
              pid: _s.pid,
              cwd: _s.supportDir,
            ),
          );
        }
        if (_questionQueue.isNotEmpty) unawaited(_recheckThenNext());
        if (_pendingOpen case (:final aid, :final action)?) {
          _pendingOpen = null;
          scheduleMicrotask(() => _openFromNotice(aid, action: action));
        }
        if (_pendingIntents.isNotEmpty) {
          final queued = List.of(_pendingIntents);
          _pendingIntents.clear();
          scheduleMicrotask(() {
            if (!mounted) return;
            for (final intent in queued) {
              _dispatchIntent(intent);
            }
          });
        }
        _startBundles();
        _startQueue();
        _homeKeeper?.daemonUp();
        if (!_offeredLostMake) {
          _offeredLostMake = true;
          scheduleMicrotask(() => unawaited(_offerLostMake()));
        }
      case CoreClosed():
        // Closed by the app's own quit: the screen stays as it is.
        _stopQueue();
      case CoreFailed():
        _stopQueue();
        _wasUp = false;
        _base.value = null;
        _launchOpen = false;
        _nav.currentState?.popUntil((r) => r.isFirst);
    }
    _revision.value++;
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    _presence.onLifecycle(state);
    // The connection is probed only in front.
    _s.connection.foreground = _presence.foreground;
    if (_presence.foreground && _backgroundQuestions.isNotEmpty) {
      _presentBackgroundQuestions();
    }
    switch (state) {
      case AppLifecycleState.resumed:
        // Back in front: work waiting for the connection is tried at once,
        // also a turn that stopped resending until now.
        _s.connection.nudge();
        _runs.onForeground();
        if (_bundlesStarted) unawaited(_checker?.onForeground());
        _shortcutsSync?.refreshLayout();
        _renderable.value = true;
        _host?.tell(const q.Woke(foreground: true));
        if (_pausedNotice) {
          _pausedNotice = false;
          unawaited(_s.background.clearPaused());
        }
      case AppLifecycleState.detached:
        // No WebView can be made for the queue's renders now.
        _renderable.value = false;
        // On Android the engine outlives its activity (ClaxApplication.kt):
        // the core and the queue's jobs go on until the process ends, and
        // the next activity shows this same app. Elsewhere a detach is
        // the end.
        if (defaultTargetPlatform != TargetPlatform.android) {
          unawaited(_shutDown());
        }
      case AppLifecycleState.paused || AppLifecycleState.hidden
          when Platform.isIOS:
        // WebKit draws nothing in the background on iOS.
        _renderable.value = false;
      case _:
        break;
    }
  }

  /// Starts the queue's worker on the ready core, once: with the settings
  /// and key as they are now, the app's inspector for its renders, and its
  /// news for the background and the notices.
  void _startQueue() {
    final start = _s.startQueue;
    final relay = _relay;
    final inspector = _s.inspector;
    if (start == null || relay == null || inspector == null) return;
    if (_host != null || _hostStarting != null) return;
    final starting = _hostStarting = () async {
      final settings = await _s.settings.load();
      String? key;
      try {
        key = await _s.key.read();
      } on Object {
        key = null;
      }
      final render = _render ??= RenderService(
        inspector: inspector,
        origins: _s.core.origins,
        available: _renderable,
      );
      final host = await start((
        settings: settings.toJson(),
        apiKey: key,
        render: render,
        onEffect: _onQueueEffect,
      ));
      if (!mounted || !_wasUp || _hostStarting == null) {
        await host.dispose();
        return;
      }
      _host = host;
      relay.attach(host.client);
    }();
    unawaited(
      starting
          .catchError((Object e) => debugPrint('clax queue: $e'))
          .whenComplete(() {
            if (identical(_hostStarting, starting)) _hostStarting = null;
          }),
    );
  }

  /// Ends the queue's worker (the core failed or closed, or the app ends);
  /// the screens keep the queue's last state.
  void _stopQueue() {
    _hostStarting = null;
    _relay?.detach();
    final host = _host;
    _host = null;
    if (host != null) unawaited(host.dispose());
    _keepAlive.end();
  }

  /// The queue worker's news: a KeepAlive holds a background run (the
  /// foreground service on Android, the background task on iOS) while
  /// jobs run; Paused says its jobs paused when the time ran out; a
  /// Notice of a job that ended while the app was away is a notification
  /// (in front, the screens' toasts say it).
  void _onQueueEffect(q.Effect e) {
    switch (e) {
      case q.KeepAlive(:final on):
        _keepAlive.apply(e);
        if (!on && _s.quitWhenIdle) {
          unawaited(_shutDown().whenComplete(() => exit(0)));
        }
      case q.Paused():
        _keepAlive.workerPaused();
      case q.Notice(:final kind, :final jobId, :final title, :final artifactId):
        if (_presence.foreground) return;
        // The notice comes before the state that shows its job ended: it
        // names the job's app itself.
        final aid = artifactId ?? _queue.state.value.job(jobId)?.artifactId;
        switch (kind) {
          case q.NoticeKind.made || q.NoticeKind.changed:
            if (aid == null) return;
            unawaited(
              _s.background.ready(
                kind == q.NoticeKind.made
                    ? '$title is ready'
                    : '$title changed',
                '${_verbs.tap} to open it',
                aid,
              ),
            );
          case q.NoticeKind.stopped:
            unawaited(
              _s.background.failed(
                'Made a start on $title',
                'It’s bigger than one go. Open Clax to keep going.',
                artifactId: aid,
              ),
            );
          case q.NoticeKind.failed:
            unawaited(
              _s.background.failed(
                'Couldn’t make $title',
                'Open Clax to try again.',
                artifactId: aid,
              ),
            );
        }
      default:
        break;
    }
  }

  /// The platform's background time is nearly spent ([BackgroundWork]'s
  /// `stopped` where it [BackgroundWork.pausesRuns]): every run is held
  /// where it is ([AppPresence.pause]), one notice names the newest run's
  /// app, and the platform is told the runs are paused once the queue's
  /// worker paused its jobs too ([QueueKeepAlive.paused]). Each run goes
  /// on by itself when Clax is back in front.
  Future<void> _pauseRuns() async {
    // The queue's jobs pause where they are (QueueKeepAlive tells the
    // worker), and go on at the next launch or when Clax is back in front.
    _presence.pause();
    if (_presence.paused) {
      if (_runs.newest case final run?) {
        _pausedNotice = true;
        await _s.background.paused(run.app ?? 'Clax', run.artifactId);
      }
    }
    // The platform hears the runs are paused once the worker's pauses are
    // answered (its Paused), or at QueueKeepAlive's bound.
    await _keepAlive.paused;
    await _s.background.pauseDone();
  }

  /// The app is about to quit (macOS: Quit, ⌘Q, or closing the last
  /// window): the core is closed before the process exits, so its store
  /// is left whole.
  @override
  Future<AppExitResponse> didRequestAppExit() async {
    await _shutDown();
    return AppExitResponse.exit;
  }

  /// How long the worker gets to wind down its change before the core
  /// is closed anyway.
  static const workerStopLimit = Duration(seconds: 2);

  /// The longest a quit waits for the core to close.
  static const coreCloseLimit = Duration(seconds: 5);

  Future<void>? _shuttingDown;

  /// Stops the worker, then closes the core, each within its limit;
  /// once, however many times it is asked.
  Future<void> _shutDown() => _shuttingDown ??= () async {
    try {
      await _runtime.close().timeout(workerStopLimit);
    } on Object {
      // Close the core anyway.
    }
    try {
      await _closeCore().timeout(coreCloseLimit);
    } on Object {
      // Quit anyway; the next launch opens the home again.
    }
    await _s.background.stop();
    await _s.notice?.clear();
  }();

  /// Closes the core; completes once it says it has closed.
  Future<void> _closeCore() {
    final state = _s.core.state;
    if (state.value case CoreClosed() || CoreFailed()) return Future.value();
    final closed = Completer<void>();
    void on() {
      if (state.value case CoreClosed() || CoreFailed()) {
        state.removeListener(on);
        if (!closed.isCompleted) closed.complete();
      }
    }

    state.addListener(on);
    _s.core.close();
    return closed.future;
  }

  Future<void> _loadSettings() async {
    final s = await _s.settings.load();
    String? key;
    try {
      key = await _s.key.read();
    } on Object {
      key = null;
    }
    if (!mounted) return;
    _settings = s;
    _developer.value = s.developer;
    _needsKey = key == null && _s.backend(s, _s.key).name == backendMessagesApi;
    _homeHost?.needsKey = _needsKey;
    _revision.value++;
  }

  /// Whether Settings is up, so a second ask (⌘, while it shows) pushes no
  /// second one.
  var _settingsUp = false;

  /// Shows Settings, unless it is already up: on the Mac its own window, in
  /// a split window with a rail its destination.
  Future<void> _openSettings() async {
    if (widget.windows != null && await MacWindows.open('settings')) return;
    if (_showInShell(SplitPlace.settings)) return;
    if (_settingsUp) return;
    _settingsUp = true;
    try {
      await _showSettings();
    } finally {
      _settingsUp = false;
    }
  }

  Future<void> _showSettings() async {
    await _nav.currentState?.push(
      MaterialPageRoute<void>(builder: (_) => _settingsScreen()),
    );
    await _loadSettings();
  }

  /// Whether the Mac lets Clax show notifications.
  static Future<bool> _macNotificationsAllowed() async =>
      await SettingsScreen.native.invokeMethod<bool>('notificationsAllowed') ??
      false;

  /// Settings over this root's services: one [tab], or all of them.
  SettingsScreen _settingsScreen({SettingsTab? tab}) => SettingsScreen(
          tab: tab,
          onSaved: () => unawaited(_loadSettings()),
          store: _s.settings,
          secureKey: _s.key,
          cliSupported: _s.cliSupported,
          asksAiConsent: _s.aiConsent.required,
          notificationsAllowed:
              _notice?.allowed ??
              (widget.windows != null ? _macNotificationsAllowed : null),
          timings: _s.timings.recent(10),
          remote: _remoteFlows == null ? null : _remoteApi,
          connect: _connect,
          fingerprint: _s.bundleKey == null
              ? null
              : () async => (await _s.bundleKey!.existing())?.fingerprint,
          homeVersion: switch (_s.shippedHome) {
            final shipped? => () async => (await shipped.release()).release,
            null => null,
          },
          home: switch (_homeHost) {
            final host? => HomeScreenControls(
              settings: host.settings,
              recovery: _homeRecovery,
              open: () {
                if (host.settings.homeAppId case final aid?) {
                  _open(aid, action: AppAction.comment);
                }
              },
              changed: host.settingsChanged,
            ),
            null => null,
          },
        );

  /// Makes an app from [request]; with [keepGoing], goes on with the make
  /// that stopped at a limit with its draft kept under that key
  /// ([AgentLoop.newApp]'s `keepGoing`).
  Future<String> _make(
    String request,
    Future<void> cancelled,
    void Function(MakeUpdate update) stage, {
    String? keepGoing,
  }) async {
    // Asked first, so nothing (the notification prompt included) comes
    // before the person's answer; Not now ends the make as Cancel does.
    if (!await _mayRun()) throw const AgentError.cancelled();
    final settings = _settings;
    final backend = _s.backend(settings, _s.key);
    unawaited(_s.background.requestPermission());
    unawaited(_s.pendingMake.save(request));
    final run = _runs.begin(
      'Making ${makingTitle(request)}',
      MakeStage.starting.label,
      app: makingTitle(request),
    );
    // Progress hook: anything that knows the run's step (these stages, or
    // streamed steps) shows it with `_runs.step(run, text)`.
    void staged(MakeStage s) {
      stage(s);
      _runs.step(run, s.label);
      // A make waiting for the connection is started again by the next
      // launch if the app ends meanwhile.
      if (s == MakeStage.offline || s == MakeStage.resuming) {
        unawaited(_s.pendingMake.waiting(request, s == MakeStage.offline));
      }
    }

    // The tool loop's stage follows its progress: writing from the first
    // event, publishing once it calls finish; the notification shows the
    // latest step.
    void progress(AgentProgress p) {
      stage(MakeProgress(p));
      if (p case ToolStarted(name: 'finish')) {
        stage(MakeStage.publishing);
      } else if (p is AttemptStarted || p is ToolStarted || p is Narration) {
        stage(MakeStage.writing);
      }
      if (progressStep(p) case final text?) _runs.step(run, text);
    }

    // The tool loop plans first: the making screen shows the plan, kept
    // under this key until the app exists.
    String? planKey;
    if (usesToolLoop(backend, inspector: _s.inspector, runner: _s.runner)) {
      planKey =
          keepGoing ??
          '$pendingPlanPrefix${_s.clock.now().microsecondsSinceEpoch}';
      stage(MakePlanKey(planKey));
    }
    _s.timings.start(sayUsable);
    final String aid;
    try {
      aid =
          await _loop(
            onPause: () => staged(MakeStage.paused),
            onOffline: () => staged(MakeStage.offline),
            onResume: () => staged(MakeStage.resuming),
            wrap: (b) => StagedBackend(b, staged),
          ).newApp(
            request,
            cancelled: cancelled,
            onProgress: progress,
            session: _runtime.worker.sessionId,
            planKey: planKey,
            keepGoing: keepGoing != null && planKey == keepGoing,
          );
    } on MakeStopped {
      _runs.end(
        run,
        const RunFailed(
          'Made a start on your app',
          'It’s bigger than one go. Open Clax to keep going.',
        ),
      );
      rethrow;
    } on AgentError catch (e) {
      _runs.end(
        run,
        e.kind == AgentErrorKind.cancelled
            ? const RunQuiet()
            : RunFailed('Couldn’t make your app', e.message),
      );
      rethrow;
    } catch (e) {
      _runs.end(
        run,
        RunFailed('Couldn’t make your app', logUserMessage('make', e)),
      );
      rethrow;
    } finally {
      unawaited(_s.pendingMake.clear(request));
    }
    unawaited(
      _titleOf(aid, fallback: request).then(
        (title) =>
            _runs.end(
              run,
              RunReady(aid, '$title is ready', '${_verbs.tap} to open it'),
            ),
      ),
    );
    // The first run planned the app: the worker builds the rest. The
    // single call, or a run that set no plan, has no build.
    if (planKey != null) {
      final plan = await _plans.get(aid).catchError((Object _) => null);
      if (plan != null && !plan.stopped && plan.todo.isNotEmpty) {
        _runtime.worker.startBuild(aid);
      }
    }
    _made = (
      aid: aid,
      extra: {
        'artifact': aid,
        'model': settings.model,
        'backend': backend.name,
      },
    );
    return aid;
  }

  /// Whether the launch's lost make was looked for.
  var _offeredLostMake = false;

  /// Takes up each make the app's last run ended before finishing: one
  /// that waited for the connection starts again by itself; the others
  /// show as interrupted tiles, for the person to make again or discard.
  /// A stopped make is not kept across launches: the drafts the last run's
  /// stopped makes kept are forgotten.
  Future<void> _offerLostMake() async {
    try {
      final kept = await _unfinished.all();
      await _unfinished.remove([
        for (final k in kept.keys)
          if (k.startsWith(pendingPlanPrefix)) k,
      ]);
    } on Object catch (e) {
      debugPrint('clax make: forgetting the stopped makes failed: $e');
    }
    // The worker isolate's queue keeps its makes in the core; the file is
    // the JSON import's then, and is left for it.
    final local = _localQueue;
    if (local == null) return;
    final left = await _s.pendingMake.takeEach();
    if (!mounted) return;
    local.recover(left);
  }

  /// The build view of make [s].
  Route<MakingResult> _makingRoute(MakeSession s) => MaterialPageRoute(
    fullscreenDialog: true,
    builder: (_) => MakingScreen(
      request: s.request,
      session: s,
      openSettings: () => unawaited(_openSettings()),
      timings: _s.timings,
      onMade: _handOver,
      build: _build,
    ),
  );

  /// Make [s] made [aid] while no build view showed it: a toast offers to
  /// open it (the notification says so when Clax is in the background).
  Future<void> _madeAway(MakeSession s, String aid) async {
    final title = await _titleOf(aid, fallback: s.request);
    _toast(
      '$title is ready',
      SnackBarAction(label: 'Open', onPressed: () => _open(aid)),
    );
  }

  /// Make [s] stopped at a limit while no build view showed it; its build
  /// view offers Keep going.
  void _stoppedAway(MakeSession s) => _toast(
    'Made a start on “${s.request}”',
    SnackBarAction(label: 'Show', onPressed: () => _showMaking(s)),
  );

  /// Forgets the draft and the plan a stopped make kept under [key].
  Future<void> _forgetMake(String key) async {
    try {
      await _unfinished.remove([key]);
      await _plans.remove(key);
    } on Object catch (e) {
      debugPrint('clax make: forgetting the stopped make $key failed: $e');
    }
  }

  /// Make [s] failed while no build view showed it; its tile shows why.
  void _failedAway(MakeSession s) => _toast(
    'Couldn’t make “${s.request}”',
    SnackBarAction(label: 'Show', onPressed: () => _showMaking(s)),
  );

  void _toast(String text, SnackBarAction action) {
    final context = _nav.currentContext;
    if (context == null || !context.mounted) return;
    ScaffoldMessenger.maybeOf(context)?.showSnackBar(
      SnackBar(
        content: Text(text, maxLines: 2, overflow: TextOverflow.ellipsis),
        action: action,
      ),
    );
  }

  /// The title of [aid], or [fallback] when the core cannot say.
  Future<String> _titleOf(String aid, {required String fallback}) async {
    try {
      return (await _api.getArtifact(aid)).artifact.title;
    } on Object {
      return fallback;
    }
  }

  void _stepChanges(String text) {
    for (final run in _changes.values) {
      _runs.step(run, text);
    }
  }

  /// Shows each change the worker runs as a background run, with its
  /// latest step.
  void _onWorker(WorkerEvent e) {
    final aid = e.artifactId;
    if (e is WorkerLanded) unawaited(_afterLanding(aid, e.version));
    if (e is WorkerProgress) {
      final run = _changes[aid];
      if (run != null) {
        if (progressStep(e.progress) case final text?) _runs.step(run, text);
      }
      return;
    }
    if (e is WorkerWorking) {
      if (_changes.containsKey(aid)) return;
      final run = _changes[aid] = _runs.begin(
        'Changing your app',
        'Working on your comment',
        artifactId: aid,
      );
      unawaited(
        _titleOf(aid, fallback: '').then((t) {
          if (t.isNotEmpty) {
            _runs.step(run, run.step, title: 'Changing $t', app: t);
          }
        }),
      );
      return;
    }
    final run = _changes.remove(aid);
    if (run == null) return;
    unawaited(
      _titleOf(aid, fallback: 'Your app').then(
        (t) => _runs.end(run, switch (e) {
          WorkerLanded() => RunReady(
            aid,
            '$t changed',
            '${_verbs.tap} to see it',
          ),
          WorkerReplied() => RunReady(
            aid,
            'Claude replied on $t',
            '${_verbs.tap} to read it',
          ),
          WorkerFailed(:final reason) => RunFailed(
            'Couldn’t change $t',
            reason,
            artifactId: aid,
          ),
          _ => const RunQuiet(),
        }),
      ),
    );
  }

  /// Shows each going build as a background run ("Building Budget · 3/7"
  /// and the step), and ends it with news when it is done, capped or
  /// failed.
  /// A tapped reminder of app [aid]: the app in front, at its route. An
  /// app that is gone says so, and its reminders are cancelled.
  void _onReminderTap(ReminderTap t) => unawaited(_reminderTapped(t));

  Future<void> _reminderTapped(ReminderTap t) async {
    if (_wasUp) {
      try {
        await _api.getArtifact(t.aid);
      } on ClaxApiError catch (e) {
        if (e.status == 404) {
          unawaited(_device?.forget(t.aid));
          final context = _nav.currentContext;
          if (context != null && context.mounted) {
            ScaffoldMessenger.maybeOf(context)?.showSnackBar(
              const SnackBar(content: Text('That app was deleted')),
            );
          }
          return;
        }
      } on Object {
        // The core did not answer: opening the app shows why.
      }
    }
    if (t.route case final r?) _routes[t.aid] = r;
    _openFromNotice(t.aid, toTop: true);
    _openRoute(t.aid);
  }

  /// Moves app [aid]'s page to the route a reminder asked for, once that
  /// app is the top one and its page is up.
  void _openRoute(String aid) {
    final top = _openApps.lastOrNull;
    final route = _routes[aid];
    if (route == null || top == null || top.aid != aid || !top.ready) return;
    _routes.remove(aid);
    unawaited(top.surface?.call(OpenRoute(route)));
  }

  /// A tap on the open app's notice: its body brings the app to the
  /// front, Comment and Threads act on it.
  void _onNoticeTap(AppNoticeTap t) => _openFromNotice(
    t.artifact,
    action: t.action == AppAction.open ? null : t.action,
    toTop: true,
  );

  /// Opens [aid] for a tapped notification, then takes [action] there,
  /// after the core is open. When [aid]'s page is the top app page it is
  /// not opened again: [toTop] closes what is over it, and [action] is
  /// taken on it.
  void _openFromNotice(String aid, {AppAction? action, bool toTop = false}) {
    if (!_wasUp || _base.value == null) {
      _pendingOpen = (aid: aid, action: action);
      return;
    }
    final top = _openApps.lastOrNull;
    if (top != null && top.aid == aid) {
      if (toTop || action != null) top.toFront();
      if (action != null) top.actions.add(action);
      return;
    }
    _open(aid, action: action);
  }

  /// An App Intent or OS shortcut the person ran ([Intents]): comment, new
  /// app, or open a specific local app.
  void _onIntent(String raw) {
    final intent = AppIntent.parse(raw);
    if (intent == null) return;
    if (!_wasUp || _base.value == null) {
      _pendingIntents.add(intent);
      return;
    }
    _dispatchIntent(intent);
  }

  void _dispatchIntent(AppIntent intent) {
    switch (intent) {
      case CommentAppIntent():
        unawaited(_commentIntent());
      case NewAppIntent():
        unawaited(_newAppIntent());
      case OpenAppIntent(:final artifactId):
        unawaited(_openAppIntent(artifactId));
    }
  }

  /// "New app" shortcut: brings Clax forward on macOS, returns to Home, and
  /// opens the New app sheet (without stacking a duplicate if already open).
  Future<void> _newAppIntent() async {
    if (widget.windows != null) unawaited(MacWindows.open('main'));
    if (_homeFlows.newSheetOpen) return;
    _nav.currentState?.popUntil((r) => r.isFirst);
    _splitKey.currentState?.go(SplitPlace.home);
    if (!mounted) return;
    _homeFlows.newApp();
  }

  /// "Open app" shortcut: verifies [aid] still exists (falling back to Home
  /// with a toast and shortcut resync on 404), brings an already-open route to
  /// front without duplicating it, or opens it on a clean `[Home, App]` stack.
  Future<void> _openAppIntent(String aid) async {
    if (widget.windows != null) unawaited(MacWindows.open('main'));
    try {
      await _api.getArtifact(aid);
    } on ClaxApiError catch (e) {
      if (e.isNotFound) {
        if (!mounted) return;
        _nav.currentState?.popUntil((r) => r.isFirst);
        _splitKey.currentState?.go(SplitPlace.home);
        _sidebar?.select(const HomeSelected());
        _homeHost?.forget(aid);
        _shortcutsSync?.syncNow();
        if (_nav.currentContext case final context? when context.mounted) {
          ScaffoldMessenger.maybeOf(context)?.showSnackBar(
            const SnackBar(content: Text('That app was deleted')),
          );
        }
        return;
      }
    } on Object {
      // The core did not answer: opening the app shows why.
    }
    if (!mounted) return;
    for (final existing in _openApps.reversed) {
      if (existing.aid == aid) {
        existing.toFront();
        _shortcutsSync?.recordOpen(aid, _s.clock.now());
        return;
      }
    }
    if (!_split) {
      _nav.currentState?.popUntil((r) => r.isFirst);
    }
    _open(aid);
  }

  /// "Comment in Clax": comment mode on the app on top; with none, on the
  /// app opened last in this launch, else on the newest app but the home
  /// app.
  Future<void> _commentIntent() async {
    if (widget.windows != null) unawaited(MacWindows.open('main'));
    if (_openApps.lastOrNull case final top?) {
      _openFromNotice(top.aid, action: AppAction.comment);
      return;
    }
    var aid = _lastOpened;
    if (aid == null) {
      final home = _homeHost?.settings.homeAppId;
      try {
        final apps = List.of(await _api.listArtifacts())
          ..sort((a, b) => b.updatedAt.compareTo(a.updatedAt));
        aid = apps.where((a) => a.id != home).firstOrNull?.id;
      } on Object {
        // The core did not answer: nothing to open.
      }
      if (!mounted) return;
    }
    if (aid == null) {
      if (_nav.currentContext case final context? when context.mounted) {
        ScaffoldMessenger.maybeOf(context)?.showSnackBar(
          const SnackBar(content: Text('No app to comment on yet')),
        );
      }
      return;
    }
    _openFromNotice(aid, action: AppAction.comment);
  }

  /// What a tapped news notification names: [questionNews] and a question
  /// ID for a question, else an app's artifact ID.
  void _onNews(String target) {
    if (target.startsWith(questionNews)) {
      _openQuestion(target.substring(questionNews.length));
    } else {
      _openFromNotice(target);
    }
  }

  /// The prefix of a question notification's target (an artifact ID never
  /// holds a colon).
  static const questionNews = 'question:';

  void _onQuestionEvent(StreamEvent e) {
    if (e.topic == 'questions' && e.type == 'resync') {
      unawaited(_recheckQuestions());
      _questionChanges.add(null);
      return;
    }
    if (e.type != 'question') return;
    final QuestionView q;
    try {
      q = QuestionView.fromJson((e.data['question']! as Map).cast());
    } on Object {
      return;
    }
    _questionChanges.add(null);
    if (q.status != 'open') {
      _seenQuestions.add(q.id);
      _openQuestions.remove(q.id);
      _backgroundQuestions.remove(q.id);
      return;
    }
    _openQuestions[q.id] = q;
    if (_seenQuestions.add(q.id)) _presentQuestion(q);
  }

  /// Drops from the open questions each one the core no longer holds
  /// open (one it withdrew while the stream was away, as at its start),
  /// so it is never presented. A failed check keeps them.
  Future<void> _recheckQuestions() async {
    // Only the questions held when the request went out: one that lands
    // while it is in flight is missing from the answer but still open.
    final asked = [..._openQuestions.keys];
    final List<QuestionView> open;
    try {
      open = await _api.questions();
    } on Object {
      return;
    }
    final ids = {for (final q in open) q.id};
    for (final qid in asked) {
      if (ids.contains(qid)) continue;
      _seenQuestions.add(qid);
      _openQuestions.remove(qid);
      _backgroundQuestions.remove(qid);
    }
  }

  /// [_nextQuestion] once the queued questions are rechecked.
  Future<void> _recheckThenNext() async {
    await _recheckQuestions();
    if (mounted) _nextQuestion();
  }

  /// Presents the questions posted while Clax was in the background that
  /// the core still holds open, as if they had just arrived in front.
  /// The check comes first, so a notification tapped on return shows its
  /// own question ahead of these.
  void _presentBackgroundQuestions() {
    final waiting = [..._backgroundQuestions];
    _backgroundQuestions.clear();
    unawaited(
      _recheckQuestions().then((_) {
        if (!mounted) return;
        _presentQuestions([
          for (final qid in waiting) ?_openQuestions[qid],
        ], posted: true);
      }),
    );
  }

  /// A new open question [q], as [_presentQuestions].
  void _presentQuestion(QuestionView q) => _presentQuestions([q]);

  /// New open questions [qs]: in the background a notification each
  /// (none when already [posted]); in front, nothing over its own app
  /// (whose screen tells it), one toast for those about other apps over an
  /// app, and the question sheet anywhere else.
  void _presentQuestions(List<QuestionView> qs, {bool posted = false}) {
    if (qs.isEmpty) return;
    if (!_presence.foreground) {
      for (final q in qs) {
        if (!posted) {
          final first = q.questions.firstOrNull?.question ?? '';
          unawaited(
            _s.background.ready(
              _questionHeading(q),
              first,
              '$questionNews${q.id}',
            ),
          );
        }
        _backgroundQuestions.add(q.id);
      }
      return;
    }
    final top = _openApps.lastOrNull;
    if (top != null && top.isCurrent()) {
      final others = [
        for (final q in qs)
          if (q.artifactId != top.aid) q,
      ];
      if (others.isNotEmpty) _toastQuestions(others);
      return;
    }
    for (final q in qs) {
      _showQuestion(q.id, asked: false);
    }
  }

  /// "`<title>` has a question", or Clax's for a question about no app.
  static String _questionHeading(QuestionView q) {
    final title = q.artifactTitle;
    return title == null || title.isEmpty
        ? 'Clax has a question'
        : '$title has a question';
  }

  /// One toast telling [qs] (in place of any toast showing): its View
  /// shows the first in the sheet and queues the rest behind it.
  void _toastQuestions(List<QuestionView> qs) {
    final context = _nav.currentContext;
    if (context == null) return;
    final heading = qs.length == 1
        ? _questionHeading(qs.single)
        : 'Clax has ${qs.length} questions';
    ScaffoldMessenger.maybeOf(context)
      ?..hideCurrentSnackBar()
      ..showSnackBar(
        SnackBar(
          content: Text(heading),
          duration: const Duration(seconds: 4),
          persist: false,
          behavior: SnackBarBehavior.floating,
          action: SnackBarAction(
            label: 'View',
            onPressed: () {
              for (final q in qs) {
                _openQuestion(q.id);
              }
            },
          ),
        ),
      );
  }

  /// Shows question [qid] in the question sheet, over whatever is on top.
  void _openQuestion(String qid) => _showQuestion(qid, asked: true);

  /// Shows question [qid] in the question sheet; while the sheet shows
  /// another, or before the core is open, queues it ([_questionQueue]): an
  /// asked one behind those asked before it but ahead of new ones. An
  /// asked one takes the place of a sheet showing a question nobody asked
  /// for, which goes back to the queue right behind it.
  void _showQuestion(String qid, {required bool asked}) {
    _backgroundQuestions.remove(qid);
    if (_sheetQuestion == qid || _sheetShown.contains(qid)) {
      if (asked) _sheetAsked = true;
      return;
    }
    final up = _base.value != null;
    final nav = _nav.currentState;
    final shown = _sheetQuestion;
    final route = _sheetRoute;
    if (asked && shown != null && !_sheetAsked && route != null) {
      _questionQueue.removeWhere((e) => e.qid == qid || e.qid == shown);
      final firstNew = _questionQueue.indexWhere((e) => !e.asked);
      _questionQueue.insertAll(
        firstNew < 0 ? _questionQueue.length : firstNew,
        [(qid: qid, asked: true), (qid: shown, asked: false)],
      );
      // The questions it showed come back after [qid]'s sheet.
      _sheetShown.clear();
      // Its completion shows the next in the queue: [qid].
      if (route.isActive) route.navigator?.removeRoute(route);
      return;
    }
    if (_sheetQuestion != null || !_wasUp || !up || nav == null) {
      final i = _questionQueue.indexWhere((e) => e.qid == qid);
      if (i >= 0) {
        if (!asked || _questionQueue[i].asked) return;
        _questionQueue.removeAt(i);
      }
      final entry = (qid: qid, asked: asked);
      final firstNew = asked ? _questionQueue.indexWhere((e) => !e.asked) : -1;
      if (firstNew < 0) {
        _questionQueue.add(entry);
      } else {
        _questionQueue.insert(firstNew, entry);
      }
      return;
    }
    _sheetQuestion = qid;
    _sheetAsked = asked;
    final shownHere = _sheetShown = <String>{};
    unawaited(
      QuestionsSheet.show(
        nav.context,
        api: _api,
        artifactId: _openQuestions[qid]?.artifactId,
        focus: qid,
        changes: _questionChanges.stream,
        onShown: shownHere.add,
      ).whenComplete(() {
        _sheetQuestion = null;
        _sheetRoute = null;
        _sheetShown = const {};
        _questionQueue.removeWhere(
          (e) => !e.asked && shownHere.contains(e.qid),
        );
        _nextQuestion();
      }),
    );
    // The sheet's route, now on top.
    nav.popUntil((r) {
      _sheetRoute = r;
      return true;
    });
  }

  /// Presents the next queued question still open: one that was asked for
  /// in the sheet, a new one as [_presentQuestions] would (so never in a
  /// sheet over an app, and those about other apps in one toast). A
  /// question known closed is skipped; one asked for but never seen on the
  /// stream (from the inbox) is shown.
  void _nextQuestion() {
    final told = <QuestionView>[];
    while (_sheetQuestion == null && _questionQueue.isNotEmpty) {
      if (!_wasUp || _base.value == null || _nav.currentState == null) {
        break;
      }
      final (:qid, :asked) = _questionQueue.removeAt(0);
      final q = _openQuestions[qid];
      if (q == null && (!asked || _seenQuestions.contains(qid))) continue;
      if (asked) {
        _showQuestion(qid, asked: true);
      } else if (_openApps.lastOrNull?.isCurrent() ?? false) {
        told.add(q!);
      } else {
        _presentQuestion(q!);
      }
    }
    _presentQuestions(told);
  }

  void _onReady(String aid, Ready r) {
    final made = _made;
    if (made == null || made.aid != aid || r.artifact != aid) return;
    _made = null;
    _s.timings.stop(sayUsable, extra: made.extra);
  }

  /// Opens app [aid] from the inbox: at [thread] (the shell selects it
  /// once its threads are listed, and the thread page opens at [comment])
  /// or at version [version] (shown once the page is ready); just the app
  /// without either.
  void _openTarget(
    String aid, {
    String? thread,
    int? version,
    String? comment,
  }) => _open(aid, thread: thread, version: version, comment: comment);

  /// Makes [change] to the settings, for every later app screen and
  /// launch.
  Future<void> _keep(void Function(AppSettings s) change) async {
    change(_settings);
    try {
      final saved = await _s.settings.load();
      change(saved);
      await _s.settings.save(saved);
    } on Object catch (e) {
      debugPrint('clax: could not keep a setting: $e');
    }
  }

  /// Opens app [aid]'s screen, at [thread] or [version] when given, and
  /// takes [action] there once it is up. The home app shown as home (not
  /// covered by the built-in home screen) is not opened a second time:
  /// the screens over the home route close and [action] is taken there,
  /// unless a thread or a version is asked for. In a split window any
  /// other app opens in the detail beside the sidebar ([_openInPane]).
  void _open(
    String aid, {
    String? thread,
    int? version,
    AppAction? action,
    String? comment,
  }) {
    final nav = _nav.currentState;
    if (nav == null) return;
    final aimed = thread != null || version != null || comment != null;
    // A split window shows the app beside its sidebar, at a thread, a
    // version or a comment, or taking an action, as asked. The home app is
    // the grid there: one opened at a thread or a version is pushed.
    final sidebar = _sidebar;
    if (_split && sidebar != null) {
      final s = _homeHost?.settings;
      final isHome = s != null && !s.builtin && s.homeAppId == aid;
      if (isHome && !aimed) {
        nav.popUntil((r) => r.isFirst);
        _splitKey.currentState?.go(SplitPlace.home);
        sidebar.select(const HomeSelected());
        if (action != null) _homeActions.add(action);
        return;
      }
      if (!isHome) {
        _openInPane(
          aid,
          thread: thread,
          version: version,
          comment: comment,
          action: action,
        );
        return;
      }
    }
    if (thread == null &&
        version == null &&
        comment == null &&
        _homeShowsApp(aid)) {
      nav.popUntil((r) => r.isFirst);
      if (action != null) _homeActions.add(action);
      return;
    }
    unawaited(
      nav.push(
        _appRoute(
          aid,
          thread: thread,
          version: version,
          action: action,
          comment: comment,
        ),
      ),
    );
  }

  /// Shows app [aid] in the split window's detail, beside the sidebar,
  /// with what was over the window closed: at [thread] (and [comment]) or
  /// [version] when given, taking [action] once it is up. Shown there
  /// already and opened at neither, it takes [action] where it is.
  void _openInPane(
    String aid, {
    String? thread,
    int? version,
    String? comment,
    AppAction? action,
  }) {
    _nav.currentState?.popUntil((r) => r.isFirst);
    _splitKey.currentState?.go(SplitPlace.home);
    final selected = AppSelected(aid);
    final shown = _selection.value == selected;
    if (shown && thread == null && version == null && comment == null) {
      if (action == null) return;
      for (final o in _openApps) {
        if (o.route == null && o.aid == aid) {
          o.actions.add(action);
          return;
        }
      }
    }
    _paneAim = (
      aid: aid,
      thread: thread,
      version: version,
      comment: comment,
      action: action,
      generation: ++_paneGeneration,
    );
    if (shown) {
      // The detail is built again, at the new aim.
      _revision.value++;
    } else {
      _sidebar?.select(selected);
    }
  }

  /// Forgets [_paneAim] once its app is no longer selected.
  void _forgetPaneAim() {
    if (_paneAim case final aim?
        when _selection.value != AppSelected(aim.aid)) {
      _paneAim = null;
    }
  }

  /// Puts new app [aid] in the place of the making screen whose [context]
  /// this is, so nothing between them shows; the app's screen covers its
  /// page until it is up, as any opening does.
  void _handOver(BuildContext context, String aid) {
    unawaited(
      Navigator.of(context)
          .pushReplacement(_appRoute(aid), result: Made(aid)),
    );
  }

  /// The route of app [aid]'s screen (see [_open], [_handOver]), which
  /// takes [action] once it is up; it counts in [_openApps] while it is
  /// pushed.
  Route<void> _appRoute(
    String aid, {
    String? thread,
    int? version,
    AppAction? action,
    String? comment,
  }) {
    final settings = _settings;
    final actions = StreamController<AppAction>.broadcast();
    late final _OpenApp open;
    final route = MaterialPageRoute<void>(
      builder: (_) => _AppPage(
        aid: aid,
        base: _base.value!,
        surface: () => open.surface = _aimed(
          _s.surface(),
          aid,
          thread: thread,
          version: version,
        ),
        screen: (base, surface) => _appScreen(
          aid: aid,
          base: base,
          surface: surface,
          settings: settings,
          actions: actions.stream,
          action: action,
          thread: thread,
          comment: comment,
          onReady: (r) {
            open.ready = true;
            _onReady(aid, r);
            _openRoute(aid);
          },
        ),
      ),
    );
    _openApps.add(
      open = _OpenApp(
        aid,
        actions,
        route: route,
        isCurrent: () => route.isCurrent,
        toFront: () => _nav.currentState?.popUntil((r) => r == route),
      ),
    );
    _lastOpened = aid;
    _shortcutsSync?.recordOpen(aid, _s.clock.now());
    unawaited(
      route.popped.whenComplete(() {
        _openApps.remove(open);
        unawaited(actions.close());
      }),
    );
    return route;
  }

  /// App [aid]'s screen on [surface] at [base], under [settings]: taking
  /// [actions] (and [action] once it is up), at [thread] and [comment] when
  /// given, telling [onReady] of each `ready`. While an update runs on the
  /// app, its page is unloaded behind a cover (bundles spec §8.4) and
  /// loads again afterwards.
  Widget _appScreen({
    required String aid,
    required Uri base,
    required AppSurface surface,
    required AppSettings settings,
    required Stream<AppAction> actions,
    required ValueChanged<Ready> onReady,
    VoidCallback? onStoppedLoading,
    bool covered = false,
    AppAction? action,
    String? thread,
    String? comment,
    AppMode mode = AppMode.app,
    VoidCallback? leave,
  }) => ValueListenableBuilder<Set<String>>(
    valueListenable: _updating,
    builder: (_, updating, child) => _UpdateGate(
      updating: updating.contains(aid),
      title: () => _titleOf(aid, fallback: ''),
      page: child!,
    ),
    child: AppScreen(
      key: ValueKey(base),
      aid: aid,
      base: base,
      api: _api,
      surface: surface,
      voice: _s.voice,
      settings: settings,
      timings: _s.timings,
      worker: _runtime.worker.events,
      // Changes are the feedback worker's unless the queue given shows
      // them: the worker isolate's queue runs makes alone.
      queue: _relay == null ? _queue : null,
      onRetry: _runtime.worker.retry,
      onStop: _runtime.worker.cancelChange,
      onCancelThread: _runtime.worker.cancelThread,
      isStopped: _runtime.worker.isStopped,
      onTryNow: _s.connection.nudge,
      initialThread: thread,
      initialComment: comment,
      onReady: onReady,
      onStoppedLoading: onStoppedLoading,
      covered: covered,
      device: _device,
      build: _build,
      home: _homeHost,
      openApp: _open,
      mode: mode,
      comments: _comments,
      notice: _notice,
      actions: actions,
      initialAction: action,
      onRallied: (aid) => unawaited(
        _keep((s) => s.rallied = {...s.rallied, aid}.toList()),
      ),
      onDictateChanged: (on) => unawaited(_keep((s) => s.dictateComments = on)),
      onCommentTabMoved: (at) => unawaited(_keep((s) => s.commentTabAt = at)),
      onThreadsWidth: (w) => unawaited(_keep((s) => s.threadsWidth = w)),
      icons: _icons,
      share: switch (_bundles) {
        final b? => (context, files) => b.share(context, aid, via: files),
        null => null,
      },
      leave: leave,
      onInspect: () => unawaited(_homeFlows.inspect(aid)),
      linked: _linkedHooks,
    ),
  );

  /// Whether the home route shows home app [aid]'s page.
  bool _homeShowsApp(String aid) {
    final s = _homeHost?.settings;
    return s != null && !s.builtin && s.homeAppId == aid && !_homeCovered;
  }

  /// Follows [host]'s home app: its first `shown` ends [homeUsable] when
  /// nothing else showed first.
  void _watchHome(HomeHost host) {
    _homeShown = host.shown.listen((aid) {
      if (!_launchOpen) return;
      _launchOpen = false;
      _s.timings.stop(homeUsable, extra: {'artifact': aid});
    });
  }

  /// The home app [aid]'s page, as the home screen ([AppMode.home]).
  Widget _homeApp(BuildContext context, String aid, HomePageHooks hooks) {
    // In a split window another selection covers the home app.
    final covered =
        hooks.covered || (_split && _selection.value is! HomeSelected);
    _homeCovered = covered;
    return _AppPage(
      aid: aid,
      base: _base.value!,
      surface: _s.surface,
      screen: (base, surface) => _appScreen(
        aid: aid,
        base: base,
        surface: surface,
        settings: _settings,
        actions: _homeActions.stream,
        mode: AppMode.home,
        onReady: (r) => _onReady(aid, r),
        onStoppedLoading: hooks.onStoppedLoading,
        covered: covered,
      ),
    );
  }

  /// [surface], which once [aid]'s page is up selects [thread] (when the
  /// shell lists it) or shows [version], once.
  static AppSurface _aimed(
    AppSurface surface,
    String aid, {
    String? thread,
    int? version,
  }) {
    if (thread == null && version == null) return surface;
    late final StreamSubscription<Object?> sub;
    var ready = false;
    void aim(HostCall c) {
      unawaited(sub.cancel());
      unawaited(surface.call(c));
    }

    sub = surface.messages.listen((m) {
      switch (m) {
        case Ready(:final artifact) when artifact == aid:
          ready = true;
          if (version != null) aim(LoadVersion(version));
        case ThreadsMsg(:final threads)
            when ready && threads.any((t) => t.id == thread):
          aim(OpenThread(thread!));
        case _:
          break;
      }
    });
    return surface;
  }

  static bool get _desktop => switch (defaultTargetPlatform) {
    TargetPlatform.android || TargetPlatform.iOS => false,
    _ => true,
  };

  Widget _home(BuildContext context) {
    if (_core case final CoreFailed failure) {
      return ErrorScreen.failed(failure, key: const ValueKey('error'));
    }
    final host = _homeHost;
    if (!_wasUp || host == null) {
      return ClaxSplash(key: const ValueKey('splash'), clock: _s.clock);
    }
    // Laid out as a split window first: the home app's cover follows the
    // selection.
    final sidebar = _sidebar;
    _split = sidebar != null && SplitShell.fits(context);
    if (!_split) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (!mounted || _split) return;
        _sidebarShown.value = null;
        // A narrow window shows the home screen; an app opens over it.
        _selection.value = const HomeSelected();
      });
    }
    // The route's own build says otherwise when it shows the home app.
    _homeCovered = true;
    final route = KeyedSubtree(
      key: const ValueKey('home'),
      child: _homeRoute(host),
    );
    if (!_split) return route;
    return SplitShell(
      key: _splitKey,
      model: sidebar!,
      home: route,
      detailFor: _splitDetail,
      sidebarWidth: _settings.sidebarWidth,
      onSidebarWidth: (w) => unawaited(_keep((s) => s.sidebarWidth = w)),
      onMenu: (id, anchor) =>
          unawaited(host.actions.menu(id, anchor, const [])),
      onSidebarShown: (shown) => _sidebarShown.value = shown,
      // The gallery's artifact_deleted takes it off the sidebar and the
      // grid.
      onDelete: _api.deleteArtifact,
      inbox: (_) => _railInbox(host),
      settings: (_) => _settingsScreen(),
    );
  }

  /// The inbox as a split window's rail destination: its list and the
  /// item beside it; the unread count is read again when it goes.
  Widget _railInbox(HomeHost host) => InboxSplit(
    api: _api,
    stream: host.stream,
    voice: _s.voice,
    icons: host.icons,
    autoDictate: _settings.dictateComments,
    linked: _checker?.status,
    linkedApps: _linkedHooks,
    onOpenApp: _openTarget,
    onOpenQuestion: _openQuestion,
    onClosed: () => unawaited(host.loadUnread()),
  );

  /// What a split window shows beside its sidebar for [s]: the app's
  /// screen, or the make's state with a way to its build view.
  Widget _splitDetail(SidebarSelection s) => switch (s) {
    AppSelected(:final id) => _paneApp(id),
    MakeSelected(:final id) => _makeDetail(id),
    HomeSelected() => const SizedBox.shrink(),
  };

  /// App [id]'s screen in the split window's detail, aimed as
  /// [_paneAim] says; one of [_openApps] (the bottom one) while it is
  /// built, which is current while the window shows it.
  Widget _paneApp(String id) {
    final aim = _paneAim?.aid == id ? _paneAim : null;
    final selected = AppSelected(id);
    return _OpenAppScope(
      key: ValueKey(aim?.generation ?? 0),
      open: () {
        final open = _OpenApp(
          id,
          StreamController<AppAction>.broadcast(),
          isCurrent: () =>
              mounted &&
              _split &&
              _selection.value == selected &&
              (_splitKey.currentState?.place ?? SplitPlace.home) ==
                  SplitPlace.home &&
              !(_nav.currentState?.canPop() ?? true),
          toFront: () => _openInPane(id),
        );
        _openApps.insert(0, open);
        _lastOpened = id;
        _shortcutsSync?.recordOpen(id, _s.clock.now());
        return open;
      },
      close: (open) {
        _openApps.remove(open);
        unawaited(open.actions.close());
      },
      builder: (open) => _AppPage(
        aid: id,
        base: _base.value!,
        surface: () => open.surface = _aimed(
          _s.surface(),
          id,
          thread: aim?.thread,
          version: aim?.version,
        ),
        screen: (base, surface) => _appScreen(
          aid: id,
          base: base,
          surface: surface,
          settings: _settings,
          actions: open.actions.stream,
          action: aim?.action,
          thread: aim?.thread,
          comment: aim?.comment,
          onReady: (r) {
            open.ready = true;
            _onReady(id, r);
            _openRoute(id);
          },
          leave: () => _sidebar?.select(const HomeSelected()),
        ),
      ),
    );
  }

  /// The detail of make [id]: its build view, or what is left to do with
  /// an interrupted make.
  Widget _makeDetail(String id) {
    final host = _homeHost;
    final kept = _paneMake;
    final s =
        host?.sessionOf(id) ?? (kept?.id == id ? kept?.session : null);
    if (host == null || s == null) return const _MakeDetail();
    _paneMake = (id: id, session: s);
    return ListenableBuilder(
      listenable: s,
      builder: (context, _) => s.interrupted
          ? _MakeDetail(
              request: s.request,
              discard: () => host.makes.dismiss(s),
              again: () => host.makes.resume(s),
            )
          : MakingScreen(
              key: ObjectKey(s),
              request: s.request,
              session: s,
              openSettings: () => unawaited(_openSettings()),
              timings: _s.timings,
              build: _build,
              onExit: (result) => _leftPane(id, s, result),
            ),
    );
  }

  /// Make [s]'s build view in the detail closed with [result]: Home is
  /// selected while the make goes on, or once it stopped, and a made app
  /// is selected ([HomeFlows.makingLeft]).
  void _leftPane(String id, MakeSession s, MakingResult? result) {
    if (_paneMake?.id == id) _paneMake = null;
    if (_selection.value == MakeSelected(id)) {
      _sidebar?.select(const HomeSelected());
    }
    unawaited(_homeFlows.makingLeft(s, result));
  }

  /// The home screen's route over [host]: the home app, or the built-in
  /// home screen.
  Widget _homeRoute(HomeHost host) {
    return HomeRoute(
      key: _homeRouteKey,
      host: host,
      app: _homeApp,
      recovery: _homeRecovery,
      onBuiltIn: () => _launchOpen = false,
      fallback: (_, banner) => Launcher(
        api: _api,
        open: _open,
        make: _make,
        timings: _s.timings,
        handOver: _handOver,
        voice: _s.voice,
        openSettings: () => unawaited(_openSettings()),
        needsKey: _needsKey,
        stream: _stream,
        onOpenTarget: _openTarget,
        onOpenQuestion: _openQuestion,
        makes: _makes,
        icons: _icons,
        inspectorPermissions: _homeFlows.inspectorPermissions,
        build: _build,
        bundles: _bundles,
        lineage: _lineages.entry,
        remote: _remoteFlows,
        host: host,
        banner: banner,
      ),
    );
  }

  /// Goes back one screen, as the platform's back would: the open app's
  /// page steps back in its own history first.
  void _back() => unawaited(_nav.currentState?.maybePop());

  @override
  Widget build(BuildContext context) {
    final macOS = defaultTargetPlatform == TargetPlatform.macOS;
    Widget app = MaterialApp(
      title: 'Clax',
      navigatorKey: _nav,
      shortcuts: macOS ? escapeShortcuts() : null,
      actions: macOS ? escapeActions(_back) : null,
      theme: claxTheme(Brightness.light, defaultTargetPlatform),
      darkTheme: claxTheme(Brightness.dark, defaultTargetPlatform),
      highContrastTheme: claxTheme(
        Brightness.light,
        defaultTargetPlatform,
        highContrast: true,
      ),
      highContrastDarkTheme: claxTheme(
        Brightness.dark,
        defaultTargetPlatform,
        highContrast: true,
      ),
      home: ListenableBuilder(
        listenable: Listenable.merge([_revision, _selection]),
        builder: (context, _) => _home(context),
      ),
      builder: (context, child) => HomeChromeReport(
        onChrome: _onChrome,
        child: switch (_s.inspector) {
          final WebViewInspector inspector => InspectorHost(
            inspector: inspector,
            size: inspectorSize(MediaQuery.sizeOf(context), desktop: _desktop),
            cover: Theme.of(context).colorScheme.surface,
            child: child ?? const SizedBox.shrink(),
          ),
          _ => child ?? const SizedBox.shrink(),
        },
      ),
    );
    // "Tap" or "Click" (ClaxVerbs) by the pointer last used anywhere in
    // the window.
    app = ClaxPointerScope(child: app);
    app = DeveloperScope(notifier: _developer, child: app);
    // The Mac's menu bar; elsewhere the same commands on the keyboard's
    // keys (Control on a Chromebook, Command on an iPad). The home
    // screen's flows exist once the core is open, which bumps the
    // revision.
    final inner = app;
    app = ListenableBuilder(
      listenable: Listenable.merge([_revision, _sidebarShown, _selection]),
      builder: (context, _) => ClaxMenuBar(
        comments: _comments,
        navigator: () => _nav.currentState,
        home: _homeHost?.actions,
        getApps: (_homeHost?.offersGetApps ?? false)
            ? _homeHost?.actions.getApps
            : null,
        settings: () => unawaited(_openSettings()),
        toggleSidebar: _sidebarShown.value == null
            ? null
            : () => _splitKey.currentState?.toggleSidebar(),
        // With Home selected in a split window, the home screen's
        // Refresh (the toolbar carries its other items there).
        reload: _sidebarShown.value == null ||
                _selection.value is! HomeSelected
            ? null
            : () => unawaited(_homeHost?.refresh()),
        titles: {
          ClaxCommand.reload:
              _sidebarShown.value != null && _selection.value is HomeSelected
              ? 'Refresh'
              : 'Reload App',
          if (_sidebarShown.value case final shown?)
            ClaxCommand.toggleSidebar: shown ? 'Hide Sidebar' : 'Show Sidebar',
        },
        child: inner,
      ),
    );
    return app;
  }
}

/// An open app page: app [aid]'s [route], and the [actions] its screen
/// takes.
class _OpenApp {
  _OpenApp(
    this.aid,
    this.actions, {
    this.route,
    required this.isCurrent,
    required this.toFront,
  });

  final String aid;
  final StreamController<AppAction> actions;

  /// The page's route; null for the app in a split window's detail.
  final Route<void>? route;

  /// Whether the app's screen is what the window shows, with nothing over
  /// it.
  final bool Function() isCurrent;

  /// Closes what is over the app's screen.
  final VoidCallback toFront;

  /// The page's surface, once built, and whether its page is up.
  AppSurface? surface;
  var ready = false;
}

/// An [_OpenApp] made by [open] while this is built, and given to [close]
/// once it goes; [builder] builds its screen.
class _OpenAppScope extends StatefulWidget {
  const _OpenAppScope({
    super.key,
    required this.open,
    required this.close,
    required this.builder,
  });

  final _OpenApp Function() open;
  final void Function(_OpenApp open) close;
  final Widget Function(_OpenApp open) builder;

  @override
  State<_OpenAppScope> createState() => _OpenAppScopeState();
}

class _OpenAppScopeState extends State<_OpenAppScope> {
  late final _open = widget.open();

  @override
  void dispose() {
    widget.close(_open);
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => widget.builder(_open);
}

/// The open app's page: a surface on the shell's origin [base], made once
/// and kept while the page is built again.
class _AppPage extends StatefulWidget {
  const _AppPage({
    required this.aid,
    required this.base,
    required this.surface,
    required this.screen,
  });

  final String aid;
  final Uri base;
  final AppSurface Function() surface;
  final Widget Function(Uri base, AppSurface surface) screen;

  @override
  State<_AppPage> createState() => _AppPageState();
}

class _AppPageState extends State<_AppPage> {
  late final AppSurface _surface = widget.surface();

  @override
  Widget build(BuildContext context) => widget.screen(widget.base, _surface);
}

/// [page] behind an [UpdatingCover] while [updating], naming the app by
/// [title], which is asked for once, when the first update starts.
class _UpdateGate extends StatefulWidget {
  const _UpdateGate({
    required this.updating,
    required this.title,
    required this.page,
  });

  final bool updating;
  final Future<String> Function() title;
  final Widget page;

  @override
  State<_UpdateGate> createState() => _UpdateGateState();
}

class _UpdateGateState extends State<_UpdateGate> {
  String? _title;
  bool _asked = false;

  void _ask() {
    if (_asked || !widget.updating) return;
    _asked = true;
    unawaited(
      widget.title().then((t) {
        if (mounted) setState(() => _title = t);
      }),
    );
  }

  @override
  void initState() {
    super.initState();
    _ask();
  }

  @override
  void didUpdateWidget(_UpdateGate old) {
    super.didUpdateWidget(old);
    _ask();
  }

  @override
  Widget build(BuildContext context) => UpdatingCover(
    updating: widget.updating,
    title: _title,
    page: (_) => widget.page,
  );
}

/// A make in a split window's detail that has no build view to show: an
/// interrupted one, with Discard and Make it again, or one that has ended.
class _MakeDetail extends StatelessWidget {
  const _MakeDetail({this.request, this.discard, this.again});

  /// The interrupted make's request; null for a make that has ended.
  final String? request;
  final VoidCallback? discard;
  final VoidCallback? again;

  @override
  Widget build(BuildContext context) {
    final r = request;
    return Scaffold(
      body: Center(
        child: ClaxEmpty(
          icon: Icons.hourglass_top_rounded,
          title: r == null ? 'This make has ended.' : 'This wasn’t finished.',
          body: r == null ? null : '“$r”',
          actions: [
            if (r != null) ...[
              ClaxButton(
                label: 'Discard',
                kind: ClaxButtonKind.destructive,
                onPressed: discard,
              ),
              ClaxButton(
                label: 'Make it again',
                kind: ClaxButtonKind.primary,
                isDefault: true,
                onPressed: again,
              ),
            ],
          ],
        ),
      ),
    );
  }
}
