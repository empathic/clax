import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:ui' show AppExitResponse;

import 'package:clax_app/agent/ai_consent.dart';
import 'package:clax_app/agent/backend.dart';
import 'package:clax_app/agent/edit_result.dart';
import 'package:clax_app/agent/loop.dart';
import 'package:clax_app/agent/prompt.dart';
import 'package:clax_app/agent/timings.dart';
import 'package:clax_app/app.dart';
import 'package:clax_app/clax/api.dart';
import 'package:clax_app/clax/fake_api.dart';
import 'package:clax_app/core/core_client.dart';
import 'package:clax_app/platform/app_notice.dart';
import 'package:clax_app/platform/app_shortcuts.dart';
import 'package:clax_app/platform/intents.dart';
import 'package:clax_app/platform/secure_key.dart';
import 'package:clax_app/platform/settings_store.dart';
import 'package:clax_app/ui/ai_consent_sheet.dart';
import 'package:clax_app/ui/app_cover.dart';
import 'package:clax_app/ui/app_screen.dart';
import 'package:clax_app/ui/host_protocol.dart';
import 'package:clax_app/ui/inspector_surface.dart';
import 'package:clax_app/ui/new_sheet.dart' show NewSheet;
import 'package:clax_app/ui/inbox/inbox_split.dart';
import 'package:clax_app/ui/launcher.dart';
import 'package:clax_app/ui/mac/windows.dart';
import 'package:clax_app/ui/making_screen.dart'
    show MakingScreen, sayFirstOutput;
import 'package:clax_app/ui/questions/question_card.dart';
import 'package:clax_app/ui/questions/questions_sheet.dart';
import 'package:clax_app/ui/settings_screen.dart';
import 'package:clax_app/ui/shortcuts.dart';
import 'package:clax_app/ui/split/sidebar.dart';
import 'package:clax_app/ui/split/split_shell.dart';
import 'package:clax_app/ui/thread_detail.dart' show ThreadDetail;
import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

import 'agent/loop_support.dart';
import 'support/fake_app_notice.dart';
import 'support/fake_core.dart';
import 'support/fake_surface.dart';
import 'support/fake_voice.dart';

const _page = '<!doctype html><title>Runs</title><h1>Runs</h1>';

class _Key implements SecureKey {
  _Key([this.value]);
  String? value;

  @override
  Future<String?> read() async => value;

  @override
  Future<void> write(String? key) async => value = key;
}

/// Reduced motion for the rest of the test: the questions sheet's mark
/// breathes until then, which no frame settles.
void _stillMotion(WidgetTester tester) {
  tester.platformDispatcher.accessibilityFeaturesTestValue =
      const FakeAccessibilityFeatures(disableAnimations: true);
  addTearDown(tester.platformDispatcher.clearAccessibilityFeaturesTestValue);
}

/// Everything AppRoot is given, as fakes the test can reach.
class _Rig {
  _Rig({
    String? key,
    AppSettings? settings,
    this.cliSupported = false,
    this.webInspector = false,
    this.notice,
    this.aiConsent = false,
    this.intents,
    this.shortcuts,
  }) : dir = Directory.systemTemp.createTempSync('app-test-'),
       key = _Key(key) {
    if (settings != null) {
      File('${dir.path}/settings.json').writeAsStringSync(
        '{"backend": "${settings.backend}", "model": "${settings.model}"}',
      );
    }
  }

  final Directory dir;
  final _Key key;
  final bool cliSupported;

  /// Whether a run asks before anything goes to the Claude API, as on iOS.
  final bool aiConsent;

  /// The open app's notice; none (as on macOS) when null.
  final FakeAppNotice? notice;

  /// The App Intents run in Clax; none when null.
  final FakeIntents? intents;

  /// Dynamic OS app shortcuts; none when null.
  final FakeAppShortcuts? shortcuts;

  /// Whether the app gets a [WebViewInspector] over fake surfaces
  /// ([inspectorSurfaces]).
  final bool webInspector;
  final inspectorSurfaces = <FakeAppSurface>[];
  final coreHost = FakeCoreHost();
  final api = FakeClaxApi();
  final timings = RecordingTimings();
  final agentTimings = RecordingTimings();
  final surfaces = <FakeAppSurface>[];
  final surfaceBases = <Uri>[];
  final backendFor = <String>[];

  /// What the agent answers; its calls can be held at a gate.
  late HeldBackend backend = HeldBackend([
    const EditResult(
      reply: 'Made a run tracker.',
      title: 'Runs',
      files: [FileWrite(path: 'index.html', content: _page)],
      edits: [],
      removed: [],
      db: [],
      capabilities: {'db': <String, Object?>{}},
      resolve: false,
    ),
  ], name: backendMessagesApi);

  AppServices services() {
    final settings = SettingsStore(File('${dir.path}/settings.json'));
    return _services(settings);
  }

  AppServices _services(SettingsStore settings) => AppServices(
    core: coreHost,
    api: (endpoint) => api,
    backend: (s, k) {
      backendFor.add(s.backend);
      return s.backend == backendClaudeCli && cliSupported
          ? HeldBackend([], name: backendClaudeCli)
          : backend;
    },
    voice: FakeVoice.unsupported('No speech here'),
    settings: settings,
    aiConsent: AiConsent(required: aiConsent, settings: settings),
    key: key,
    timings: timings,
    agentTimings: agentTimings,
    surface: () {
      surfaceBases.add(Uri.parse(coreHost.origins.shell));
      final s = FakeAppSurface();
      surfaces.add(s);
      return s;
    },
    installId: 'install',
    supportDir: dir.path,
    prompts: PromptBuilder(rootBundle),
    cliSupported: cliSupported,
    notice: notice,
    intents: intents,
    shortcuts: shortcuts,
    inspector: webInspector
        ? WebViewInspector(
            surface: (_) {
              final s = FakeAppSurface();
              inspectorSurfaces.add(s);
              return s;
            },
          )
        : null,
    pid: 42,
  );

  void dispose() => dir.deleteSync(recursive: true);
}

void main() {
  late _Rig rig;

  /// Pumps the app over [r] in a window of [size]: an Android phone's by
  /// default on Android, where a wider window lays out as a split one, and
  /// the test's own window elsewhere.
  Future<void> pumpApp(
    WidgetTester tester,
    _Rig r, {
    WindowContents? windows,
    Size? size,
  }) async {
    size ??= defaultTargetPlatform == TargetPlatform.android
        ? const Size(412, 915)
        : null;
    if (size != null) {
      tester.view.physicalSize = size;
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.reset);
    }
    rig = r;
    addTearDown(r.dispose);
    await tester.pumpWidget(AppRoot(services: r.services(), windows: windows));
    await tester.pump();
  }

  /// Says the core is ready, then lets the splash's breath come due, so
  /// the wait it started on the wall clock is not left pending.
  Future<void> up(WidgetTester tester) async {
    rig.coreHost.set(const CoreReady());
    await tester.pumpAndSettle();
    await tester.pump(const Duration(milliseconds: 600));
  }

  /// Pumps through a route transition, without waiting for the page's
  /// cover (an endless progress indicator) to go.
  Future<void> pumpRoute(WidgetTester tester) async {
    for (var i = 0; i < 5; i++) {
      await tester.pump(const Duration(milliseconds: 200));
    }
  }

  /// Opens [aid] (a new tile) from the launcher, and has its shell report
  /// `ready`.
  Future<void> openApp(WidgetTester tester, String aid) async {
    rig.api.emit('version', {'artifact_id': aid});
    await tester.pumpAndSettle();
    await tester.tap(find.text('Runs'));
    await pumpRoute(tester);
    rig.surfaces.last.push(
      Ready(artifact: aid, version: 1, latest: 1, file: 'index.html'),
    );
    await tester.pumpAndSettle();
  }

  Future<void> submit(WidgetTester tester, String request) async {
    await tester.tap(find.text('New app'));
    await tester.pumpAndSettle();
    await tester.enterText(find.byType(TextField), request);
    await tester.pump();
    await tester.tap(find.text('Make it'));
    await tester.pump();
  }

  testWidgets('the launcher shows while the core opens, without waiting '
      'for it', (tester) async {
    await pumpApp(tester, _Rig(key: 'sk-ant-x'));
    await tester.pumpAndSettle();
    expect(rig.coreHost.state.value, isA<CoreOpening>());
    expect(find.byKey(const ValueKey('splash')), findsNothing);
    expect(find.text('New app'), findsOneWidget);
    await up(tester);
    expect(find.text('New app'), findsOneWidget);
  });

  testWidgets('a core that did not open shows the error screen with its '
      'details under Details, and no Try again', (tester) async {
    await pumpApp(tester, _Rig(key: 'sk-ant-x'));
    rig.coreHost.set(
      const CoreFailed(
        'migration_failed',
        'migration 44 failed: no such table',
        '/h/backups/clax.db.1',
      ),
    );
    await tester.pumpAndSettle();
    expect(find.text('New app'), findsNothing);
    expect(find.text('Clax couldn’t start'), findsOneWidget);
    expect(find.text('Try again'), findsNothing);
    expect(find.textContaining('migration_failed'), findsNothing);
    await tester.tap(find.text('Details'));
    await tester.pumpAndSettle();
    expect(
      find.textContaining('The backup made before it: /h/backups/clax.db.1'),
      findsOneWidget,
    );
  });

  testWidgets('a core that failed before the app started shows the error '
      'screen', (tester) async {
    final r = _Rig(key: 'sk-ant-x');
    r.coreHost.set(
      const CoreFailed('open_failed', 'the store did not open', null),
    );
    await pumpApp(tester, r);
    await tester.pumpAndSettle();
    expect(tester.takeException(), isNull);
    expect(find.text('Clax couldn’t start'), findsOneWidget);
  });

  testWidgets('a failure while an app is open goes back to the error screen', (
    tester,
  ) async {
    await pumpApp(tester, _Rig(key: 'sk-ant-x'));
    await up(tester);
    final aid = rig.api.seedArtifact('Runs', {'index.html': _page});
    await openApp(tester, aid);
    expect(find.byType(AppScreen), findsOneWidget);

    rig.coreHost.set(
      const CoreFailed('open_failed', 'the store did not open', null),
    );
    await tester.pumpAndSettle();
    expect(find.byType(AppScreen), findsNothing);
    expect(find.text('Clax couldn’t start'), findsOneWidget);
    await tester.tap(find.text('Details'));
    await tester.pumpAndSettle();
    expect(find.text('the store did not open'), findsOneWidget);
  });

  testWidgets('resuming leaves the core alone; detaching closes it, '
      'off Android', (
    tester,
  ) async {
    await pumpApp(tester, _Rig(key: 'sk-ant-x'));
    await up(tester);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.hidden);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.hidden);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
    await tester.pump();
    expect(rig.coreHost.closeCalls, 0);

    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.hidden);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.detached);
    await tester.pumpAndSettle();
    expect(rig.coreHost.closeCalls, 1);
  }, variant: TargetPlatformVariant({TargetPlatform.iOS, TargetPlatform.macOS}));

  testWidgets('on Android a detach leaves the core open: the engine '
      'outlives its activity', (tester) async {
    await pumpApp(tester, _Rig(key: 'sk-ant-x'));
    await up(tester);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.hidden);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.detached);
    await tester.pumpAndSettle();
    expect(rig.coreHost.closeCalls, 0);
    // The next activity attaches to the same engine.
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
    await tester.pump();
    expect(rig.coreHost.closeCalls, 0);
  }, variant: TargetPlatformVariant.only(TargetPlatform.android));

  testWidgets('quitting the app stops the worker, then closes the core', (
    tester,
  ) async {
    await pumpApp(tester, _Rig(key: 'sk-ant-x'));
    await up(tester);
    await until(() => rig.api.waitingPolls == 1);
    final response = await tester.binding.handleRequestAppExit();
    expect(response, AppExitResponse.exit);
    expect(rig.coreHost.closeCalls, 1);
    // The worker no longer polls: a released poll is not followed by
    // another.
    final polls = rig.api.callNames.where((n) => n == 'pollFeedback').length;
    rig.api.releasePolls();
    await tester.pump();
    expect(rig.api.callNames.where((n) => n == 'pollFeedback').length, polls);
    // A detach after the quit does not close it twice.
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.detached);
    await tester.pump();
    expect(rig.coreHost.closeCalls, 1);
  });

  testWidgets('New runs the agent with its stages, then opens the app screen '
      'for the new ID; say-usable runs from Make to its first ready', (
    tester,
  ) async {
    await pumpApp(tester, _Rig(key: 'sk-ant-x'));
    await up(tester);
    rig.backend.gate = Completer<void>();
    await submit(tester, 'a tracker for my runs');
    await tester.pump(const Duration(milliseconds: 400));
    // The make starts at Make; its build view's first-output timing as the
    // view shows.
    expect(rig.timings.started, unorderedEquals([sayFirstOutput, sayUsable]));
    expect(find.text('Writing your app'), findsOneWidget);

    rig.backend.gate!.complete();
    await pumpRoute(tester);
    final created = (await rig.api.listArtifacts()).single;
    expect(find.byType(AppScreen), findsOneWidget);
    expect(rig.surfaces.single.loads, [
      AppScreen.appUrl(Uri.parse(rig.coreHost.origins.shell), created.id),
    ]);
    expect(rig.backend.seen.single.userText, contains('a tracker for my runs'));
    expect(rig.agentTimings.stopped.map((r) => r.name), [
      agentNewTiming,
    ], reason: 'the agent run goes to its own store');
    expect(rig.timings.stopped, isEmpty);

    rig.surfaces.single.push(
      Ready(artifact: created.id, version: 1, latest: 1, file: 'index.html'),
    );
    await tester.pumpAndSettle();
    expect(rig.timings.stopped.map((r) => r.name), [sayUsable]);
    expect(rig.timings.stopped.single.extra['artifact'], created.id);

    // Later readies (a reload, a new version) are not new apps.
    rig.surfaces.single.push(
      Ready(artifact: created.id, version: 1, latest: 1, file: 'index.html'),
    );
    await tester.pumpAndSettle();
    expect(rig.timings.stopped, hasLength(1));
  });

  testWidgets('Cancel stops the run and nothing is made', (tester) async {
    await pumpApp(tester, _Rig(key: 'sk-ant-x'));
    await up(tester);
    rig.backend.gate = Completer<void>();
    await submit(tester, 'a tracker for my runs');
    await rig.backend.arrived.future;
    await tester.pump(const Duration(milliseconds: 400));
    await tester.tap(find.text('Cancel'));
    await tester.pumpAndSettle();
    final cancelled = rig.backend.seen.single.cancelled;
    expect(cancelled, isNotNull);
    var fired = false;
    unawaited(cancelled!.then((_) => fired = true));
    await tester.pump();
    expect(fired, isTrue);
    expect(rig.api.callNames, isNot(contains('createArtifact')));
    expect(find.byType(AppScreen), findsNothing);
  });

  group('on iOS a make asks before anything goes to the Claude API', () {
    testWidgets('nothing is sent until Allow, which is kept; the make then '
        'runs', (tester) async {
      await pumpApp(tester, _Rig(key: 'sk-ant-x', aiConsent: true));
      await up(tester);
      await submit(tester, 'a tracker for my runs');
      await pumpRoute(tester);
      expect(find.text(aiConsentTitle), findsOneWidget);
      expect(rig.backend.seen, isEmpty);
      expect(rig.api.callNames, isNot(contains('createArtifact')));

      await tester.tap(find.text('Allow'));
      await pumpRoute(tester);
      expect(find.text(aiConsentTitle), findsNothing);
      expect(rig.backend.seen, hasLength(1));
      expect(find.byType(AppScreen), findsOneWidget);
      final kept = SettingsStore(File('${rig.dir.path}/settings.json'));
      expect((await kept.load()).aiConsent, isTrue);
    });

    testWidgets('Not now ends the make as Cancel does: the build view '
        'closes, nothing is made and nothing is sent', (tester) async {
      await pumpApp(tester, _Rig(key: 'sk-ant-x', aiConsent: true));
      await up(tester);
      await submit(tester, 'a tracker for my runs');
      await pumpRoute(tester);
      await tester.tap(find.text('Not now'));
      await pumpRoute(tester);
      expect(find.text(aiConsentTitle), findsNothing);
      expect(find.byType(MakingScreen), findsNothing);
      expect(find.byKey(const ValueKey('making-tile')), findsNothing);
      expect(rig.backend.seen, isEmpty);
      expect(rig.api.callNames, isNot(contains('createArtifact')));
      expect(find.text('New app'), findsOneWidget);
    });

    testWidgets('where it is not required (Android, macOS) no sheet shows', (
      tester,
    ) async {
      await pumpApp(tester, _Rig(key: 'sk-ant-x'));
      await up(tester);
      rig.backend.gate = Completer<void>();
      await submit(tester, 'a tracker for my runs');
      await rig.backend.arrived.future;
      await pumpRoute(tester);
      expect(find.text(aiConsentTitle), findsNothing);
      rig.backend.gate!.complete();
      await pumpRoute(tester);
    });
  });

  testWidgets('back leaves the make running; once made a toast offers to '
      'open the app', (tester) async {
    await pumpApp(tester, _Rig(key: 'sk-ant-x'));
    await up(tester);
    rig.backend.gate = Completer<void>();
    await submit(tester, 'a tracker for my runs');
    await rig.backend.arrived.future;
    await pumpRoute(tester);
    await tester.tap(find.byKey(const ValueKey('build-back')));
    await pumpRoute(tester);
    expect(find.byType(MakingScreen), findsNothing);
    expect(find.byKey(const ValueKey('making-tile')), findsOneWidget);
    final cancelled = rig.backend.seen.single.cancelled!;
    var fired = false;
    unawaited(cancelled.then((_) => fired = true));
    await tester.pump();
    expect(fired, isFalse);

    rig.backend.gate!.complete();
    await pumpRoute(tester);
    final created = (await rig.api.listArtifacts()).single;
    expect(find.text('${created.title} is ready'), findsOneWidget);
    expect(find.byKey(const ValueKey('making-tile')), findsNothing);
    await tester.tap(find.text('Open'));
    await pumpRoute(tester);
    expect(find.byType(AppScreen), findsOneWidget);
  });

  testWidgets('on macOS Esc leaves the build view (the make goes on) and '
      'the chromeless app screen', (tester) async {
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(SystemChannels.menu, (_) async => null);
    addTearDown(
      () => TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
          .setMockMethodCallHandler(SystemChannels.menu, null),
    );
    await pumpApp(tester, _Rig(key: 'sk-ant-x'));
    await up(tester);
    rig.backend.gate = Completer<void>();
    await submit(tester, 'a tracker for my runs');
    await rig.backend.arrived.future;
    await pumpRoute(tester);
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await pumpRoute(tester);
    expect(find.byType(MakingScreen), findsNothing);
    expect(find.byKey(const ValueKey('making-tile')), findsOneWidget);

    rig.backend.gate!.complete();
    await pumpRoute(tester);
    final created = (await rig.api.listArtifacts()).single;
    await tester.tap(find.text(created.title).first);
    await pumpRoute(tester);
    expect(find.byType(AppScreen), findsOneWidget);
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await pumpRoute(tester);
    expect(find.byType(AppScreen), findsNothing);
    expect(find.text('New app'), findsOneWidget);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets('a wide Mac window is a split one: an app chosen in the sidebar '
      'opens beside it, and Back goes to Home', (tester) async {
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(SystemChannels.menu, (_) async => null);
    addTearDown(
      () => TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
          .setMockMethodCallHandler(SystemChannels.menu, null),
    );
    await pumpApp(
      tester,
      _Rig(key: 'sk-ant-x'),
      size: const Size(1200, 800),
    );
    final aid = rig.api.seedArtifact('Runs', {'index.html': _page});
    await up(tester);
    rig.api.emit('version', {'artifact_id': aid});
    await tester.pumpAndSettle();
    expect(find.byType(SplitShell), findsOneWidget);
    await tester.tap(
      find.descendant(of: find.byType(ClaxSidebar), matching: find.text('Runs')),
    );
    await pumpRoute(tester);
    expect(find.byType(AppScreen), findsOneWidget);
    // Beside the sidebar, not a route over it.
    expect(find.byType(ClaxSidebar), findsOneWidget);
    expect(tester.state<NavigatorState>(find.byType(Navigator).first).canPop(), isFalse);
    await tester.binding.handlePopRoute();
    await pumpRoute(tester);
    expect(find.byType(AppScreen), findsNothing);
    expect(find.text('New app'), findsOneWidget);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets('a wide Mac window makes a new app in its detail: Back leaves '
      'the make going, its row shows it again, and once made the app opens '
      'beside the sidebar', (tester) async {
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(SystemChannels.menu, (_) async => null);
    addTearDown(
      () => TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
          .setMockMethodCallHandler(SystemChannels.menu, null),
    );
    NavigatorState nav() =>
        tester.state<NavigatorState>(find.byType(Navigator).first);
    await pumpApp(
      tester,
      _Rig(key: 'sk-ant-x'),
      size: const Size(1200, 800),
    );
    await up(tester);
    expect(find.byType(SplitShell), findsOneWidget);
    rig.backend.gate = Completer<void>();
    await tester.tap(find.text('New app'));
    await tester.pumpAndSettle();
    // The sheet's field, not the sidebar's filter.
    await tester.enterText(
      find.descendant(
        of: find.byType(NewSheet),
        matching: find.byType(TextField),
      ),
      'a tracker for my runs',
    );
    await tester.pump();
    await tester.tap(find.text('Make it'));
    await tester.pump();
    await rig.backend.arrived.future;
    await pumpRoute(tester);
    expect(find.byType(MakingScreen), findsOneWidget);
    expect(find.byType(ClaxSidebar), findsOneWidget);
    expect(nav().canPop(), isFalse, reason: 'in the detail, not a route');
    final cancelled = rig.backend.seen.single.cancelled!;
    var fired = false;
    unawaited(cancelled.then((_) => fired = true));

    await tester.binding.handlePopRoute();
    await pumpRoute(tester);
    expect(find.byType(MakingScreen), findsNothing);
    expect(find.text('New app'), findsOneWidget);
    expect(fired, isFalse);

    await tester.tap(
      find.descendant(
        of: find.byType(ClaxSidebar),
        matching: find.text('a tracker for my runs'),
      ),
    );
    await pumpRoute(tester);
    expect(find.byType(MakingScreen), findsOneWidget);

    rig.backend.gate!.complete();
    await pumpRoute(tester);
    expect(find.byType(MakingScreen), findsNothing);
    expect(find.byType(AppScreen), findsOneWidget);
    expect(find.byType(ClaxSidebar), findsOneWidget);
    expect(nav().canPop(), isFalse);
  }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

  testWidgets('a wide Android window shows Settings and Inbox beside its '
      'rail, not over it, and Back goes Home', (tester) async {
    NavigatorState nav() =>
        tester.state<NavigatorState>(find.byType(Navigator).first);
    Finder rail(String label) => find.descendant(
      of: find.byKey(const ValueKey('split-rail')),
      matching: find.text(label),
    );
    await pumpApp(
      tester,
      _Rig(key: 'sk-ant-x'),
      size: const Size(1280, 800),
    );
    await up(tester);
    expect(find.byType(SplitShell), findsOneWidget);
    await tester.tap(rail('Settings'));
    await pumpRoute(tester);
    expect(find.byType(SettingsScreen), findsOneWidget);
    expect(nav().canPop(), isFalse, reason: 'beside the rail, not a route');
    await tester.binding.handlePopRoute();
    await pumpRoute(tester);
    expect(find.byType(SettingsScreen), findsNothing);
    expect(find.byType(SplitShell), findsOneWidget);

    await tester.tap(rail('Inbox'));
    await pumpRoute(tester);
    expect(find.byType(InboxSplit), findsOneWidget);
    expect(nav().canPop(), isFalse);
    await tester.tap(rail('Home'));
    await pumpRoute(tester);
    expect(find.byType(InboxSplit), findsNothing);
  }, variant: TargetPlatformVariant.only(TargetPlatform.android));

  testWidgets('beside a wide Android rail the built-in home screen leaves New '
      'app, Inbox and Settings to the rail; at 700 its own Inbox opens the '
      'rail\'s', (tester) async {
    NavigatorState nav() =>
        tester.state<NavigatorState>(find.byType(Navigator).first);
    Finder inLauncher(Finder f) =>
        find.descendant(of: find.byType(Launcher), matching: f);
    await pumpApp(
      tester,
      _Rig(key: 'sk-ant-x'),
      size: const Size(1280, 800),
    );
    await up(tester);
    expect(find.byType(Launcher), findsOneWidget);
    expect(inLauncher(find.byType(SliverAppBar)), findsNothing);
    expect(inLauncher(find.byType(FloatingActionButton)), findsNothing);
    await tester.pumpWidget(const SizedBox());

    await pumpApp(tester, _Rig(key: 'sk-ant-x'), size: const Size(700, 900));
    await up(tester);
    expect(find.byType(SplitShell), findsOneWidget);
    await tester.tap(inLauncher(find.byTooltip('Inbox')));
    await pumpRoute(tester);
    expect(find.byType(InboxSplit), findsOneWidget);
    expect(find.byKey(const ValueKey('split-rail')), findsOneWidget);
    expect(nav().canPop(), isFalse, reason: 'beside the rail, not a route');
  }, variant: TargetPlatformVariant.only(TargetPlatform.android));

  group('a split window opens an app aimed somewhere beside its sidebar', () {
    ThreadSummary thread(String id) => ThreadSummary(
      id: id,
      status: 'open',
      summary: 'Bigger',
      sent: true,
      comments: 2,
      version: 1,
    );
    NavigatorState nav(WidgetTester tester) =>
        tester.state<NavigatorState>(find.byType(Navigator).first);

    Future<void> aimed(WidgetTester tester, Finder beside) async {
      final aid = rig.api.seedArtifact('Runs', {'index.html': _page});
      final launcher = tester.widget<Launcher>(find.byType(Launcher));

      launcher.onOpenTarget!(aid, thread: 't1', comment: 'c7');
      await pumpRoute(tester);
      expect(find.byType(AppScreen), findsOneWidget);
      expect(beside, findsOneWidget);
      expect(nav(tester).canPop(), isFalse, reason: 'beside, not a route');
      final screen = tester.widget<AppScreen>(find.byType(AppScreen));
      expect((screen.initialThread, screen.initialComment), ('t1', 'c7'));
      final page = rig.surfaces.last;
      page.push(Ready(artifact: aid, version: 2, latest: 2, file: 'index.html'));
      page.push(ThreadsMsg([thread('t1')]));
      await pumpRoute(tester);
      expect(page.js, contains(const OpenThread('t1').toJs()));

      // The same app at a version: its page opens again there.
      launcher.onOpenTarget!(aid, version: 1);
      await pumpRoute(tester);
      expect(nav(tester).canPop(), isFalse);
      final again = rig.surfaces.last;
      expect(again, isNot(same(page)));
      expect(page.disposed, isTrue);
      expect(find.byType(AppScreen), findsOneWidget);
      again.push(Ready(artifact: aid, version: 2, latest: 2, file: 'index.html'));
      await tester.pump();
      expect(again.js, contains(const LoadVersion(1).toJs()));
    }

    testWidgets('on wide Android, at a thread or a version', (tester) async {
      await pumpApp(
        tester,
        _Rig(key: 'sk-ant-x'),
        size: const Size(1280, 800),
      );
      await up(tester);
      await aimed(tester, find.byKey(const ValueKey('split-rail')));
    }, variant: TargetPlatformVariant.only(TargetPlatform.android));

    testWidgets('in a wide Mac window, at a thread or a version', (
      tester,
    ) async {
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
          .setMockMethodCallHandler(SystemChannels.menu, (_) async => null);
      addTearDown(
        () => TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
            .setMockMethodCallHandler(SystemChannels.menu, null),
      );
      await pumpApp(
        tester,
        _Rig(key: 'sk-ant-x'),
        size: const Size(1200, 800),
      );
      await up(tester);
      await aimed(tester, find.byType(ClaxSidebar));
    }, variant: TargetPlatformVariant.only(TargetPlatform.macOS));

    testWidgets('on wide Android a notice\'s action opens its app beside the '
        'rail, and a later one reaches that same screen', (tester) async {
      final notice = FakeAppNotice();
      await pumpApp(
        tester,
        _Rig(key: 'sk-ant-x', notice: notice),
        size: const Size(1280, 800),
      );
      await up(tester);
      final runs = rig.api.seedArtifact('Runs', {'index.html': _page});
      notice.tap(runs, AppAction.comment);
      await pumpRoute(tester);
      expect(nav(tester).canPop(), isFalse, reason: 'beside, not a route');
      expect(find.byKey(const ValueKey('split-rail')), findsOneWidget);
      final screen = tester.widget<AppScreen>(find.byType(AppScreen));
      expect((screen.aid, screen.initialAction), (runs, AppAction.comment));
      rig.surfaces.last.push(
        Ready(artifact: runs, version: 1, latest: 1, file: 'index.html'),
      );
      await tester.pumpAndSettle();
      // The cover's mark showed while the route came in: its breath ends.
      await tester.pump(AppCover.markHold);
      expect(find.byKey(const ValueKey('comment-bar')), findsOneWidget);
      expect(notice.shown, '$runs Runs');

      final surfaces = rig.surfaces.length;
      notice.tap(runs, AppAction.threads);
      await tester.pumpAndSettle();
      expect(find.byKey(const ValueKey('app-panel')), findsOneWidget);
      expect(rig.surfaces, hasLength(surfaces), reason: 'not opened again');
      expect(find.byType(AppScreen), findsOneWidget);
    }, variant: TargetPlatformVariant.only(TargetPlatform.android));
  });

  testWidgets('beside a wide Android rail the list pane\'s search filters the '
      'built-in home screen\'s grid', (tester) async {
    Finder inLauncher(Finder f) =>
        find.descendant(of: find.byType(Launcher), matching: f);
    final r = _Rig(key: 'sk-ant-x');
    r.api.seedArtifact('Runs', {'index.html': _page});
    r.api.seedArtifact('Notes', {'index.html': _page});
    await pumpApp(tester, r, size: const Size(1280, 800));
    await up(tester);
    expect(inLauncher(find.text('Runs')), findsOneWidget);
    expect(inLauncher(find.text('Notes')), findsOneWidget);
    await tester.enterText(
      find.byKey(const ValueKey('list-pane-search')),
      'NOT',
    );
    await tester.pumpAndSettle();
    expect(inLauncher(find.text('Runs')), findsNothing);
    expect(inLauncher(find.text('Notes')), findsOneWidget);
    await tester.enterText(
      find.byKey(const ValueKey('list-pane-search')),
      'tide',
    );
    await tester.pumpAndSettle();
    expect(inLauncher(find.text('No apps match “tide”')), findsOneWidget);
    await tester.enterText(find.byKey(const ValueKey('list-pane-search')), '');
    await tester.pumpAndSettle();
    expect(inLauncher(find.text('Runs')), findsOneWidget);
  }, variant: TargetPlatformVariant.only(TargetPlatform.android));

  testWidgets('an Android phone has no split window, and an app opens over '
      'the home screen', (tester) async {
    await pumpApp(tester, _Rig(key: 'sk-ant-x'));
    final aid = rig.api.seedArtifact('Runs', {'index.html': _page});
    await up(tester);
    expect(find.byType(SplitShell), findsNothing);
    await openApp(tester, aid);
    expect(find.byType(AppScreen), findsOneWidget);
    expect(tester.state<NavigatorState>(find.byType(Navigator).first).canPop(), isTrue);
  });

  testWidgets('without an API key the launcher asks for one; Claude Code '
      'needs none', (tester) async {
    await pumpApp(tester, _Rig());
    await up(tester);
    expect(
      find.text('Add your Claude API key to start making apps'),
      findsOneWidget,
    );
    await tester.pumpWidget(const SizedBox());

    await pumpApp(
      tester,
      _Rig(
        settings: AppSettings(backend: backendClaudeCli),
        cliSupported: true,
      ),
    );
    await up(tester);
    expect(
      find.text('Add your Claude API key to start making apps'),
      findsNothing,
    );
  });

  testWidgets('a key added in Settings clears the banner', (tester) async {
    await pumpApp(tester, _Rig());
    await up(tester);
    await tester.tap(find.byTooltip('Settings'));
    await tester.pumpAndSettle();
    expect(find.text('Claude Code on this Mac'), findsNothing);
    rig.key.value = 'sk-ant-new';
    await tester.pageBack();
    await tester.pumpAndSettle();
    expect(
      find.text('Add your Claude API key to start making apps'),
      findsNothing,
    );
  });

  testWidgets(
    'on macOS the menu bar is the native one; View › Show Threads works only '
    'with an app open, and Settings… opens Settings once',
    (tester) async {
      final enabled = <int, bool>{};
      tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
        MacMenu.channel,
        (call) async {
          if (call.method == 'setEnabled') {
            final args = call.arguments as Map<Object?, Object?>;
            enabled[args['tag']! as int] = args['enabled']! as bool;
          }
          return null;
        },
      );
      final flutterMenus = <MethodCall>[];
      tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
        SystemChannels.menu,
        (call) async {
          flutterMenus.add(call);
          return null;
        },
      );
      addTearDown(() {
        tester.binding.defaultBinaryMessenger
          ..setMockMethodCallHandler(MacMenu.channel, null)
          ..setMockMethodCallHandler(SystemChannels.menu, null);
      });
      Future<void> choose(ClaxCommand c) async {
        await tester.binding.defaultBinaryMessenger.handlePlatformMessage(
          MacMenu.channel.name,
          MacMenu.channel.codec.encodeMethodCall(MethodCall('command', c.tag)),
          (_) {},
        );
        await tester.pumpAndSettle();
      }

      await pumpApp(tester, _Rig(key: 'sk-ant-x'));
      await up(tester);
      expect(flutterMenus, isEmpty, reason: 'no PlatformMenuBar');
      expect(enabled[ClaxCommand.toggleThreads.tag], isFalse);
      expect(enabled[ClaxCommand.newApp.tag], isTrue);
      expect(enabled[ClaxCommand.settings.tag], isTrue);

      final aid = rig.api.seedArtifact('Runs', {'index.html': _page});
      await openApp(tester, aid);
      expect(enabled[ClaxCommand.toggleThreads.tag], isTrue);
      await choose(ClaxCommand.toggleThreads);
      expect(find.byKey(const ValueKey('app-panel')), findsOneWidget);

      // Back closes the panel, then leaves the app.
      await tester.binding.handlePopRoute();
      await tester.pumpAndSettle();
      await tester.binding.handlePopRoute();
      await tester.pumpAndSettle();
      expect(find.byType(AppScreen), findsNothing);
      expect(enabled[ClaxCommand.toggleThreads.tag], isFalse);

      await choose(ClaxCommand.settings);
      expect(find.byType(SettingsScreen), findsOneWidget);
      await choose(ClaxCommand.settings);
      expect(find.byType(SettingsScreen), findsOneWidget);
      // Home closes it, down to the grid.
      await choose(ClaxCommand.home);
      expect(find.byType(SettingsScreen), findsNothing);
    },
    variant: TargetPlatformVariant.only(TargetPlatform.macOS),
  );

  testWidgets(
    'on macOS Settings… and Inbox open their own windows, which show the '
    'tabs and the inbox over the same services; without a window they are '
    'screens again',
    (tester) async {
      final opened = <Object?>[];
      var answer = true;
      tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
        MacWindows.channel,
        (call) async {
          if (call.method != 'open') return null;
          opened.add((call.arguments as Map)['kind']);
          return answer;
        },
      );
      addTearDown(
        () => tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
          MacWindows.channel,
          null,
        ),
      );
      Future<void> choose(ClaxCommand c) async {
        await tester.binding.defaultBinaryMessenger.handlePlatformMessage(
          MacMenu.channel.name,
          MacMenu.channel.codec.encodeMethodCall(MethodCall('command', c.tag)),
          (_) {},
        );
        await tester.pumpAndSettle();
      }

      final windows = WindowContents();
      addTearDown(windows.dispose);
      await pumpApp(tester, _Rig(key: 'sk-ant-x'), windows: windows);
      await up(tester);

      await choose(ClaxCommand.settings);
      expect(opened, ['settings']);
      expect(find.byType(SettingsScreen), findsNothing, reason: 'a window');
      expect(windows.build('settings', 1), isNotNull);
      expect(windows.build('inbox', 1), isNotNull);

      await choose(ClaxCommand.inbox);
      expect(opened, ['settings', 'inbox']);
      expect(find.byType(InboxSplit), findsNothing);

      answer = false;
      await choose(ClaxCommand.settings);
      expect(find.byType(SettingsScreen), findsOneWidget);
    },
    variant: TargetPlatformVariant.only(TargetPlatform.macOS),
  );

  testWidgets('once the core opens the app holds one stream on gallery, '
      'inbox and questions, which the launcher follows', (tester) async {
    await pumpApp(tester, _Rig(key: 'sk-ant-x'));
    await up(tester);
    final subscribed = [
      for (final c in rig.api.calls)
        if (c.name == 'streamSubscribe') c.args['topics'],
    ];
    expect(subscribed.first, ['gallery', 'inbox', 'questions']);
    final launcher = tester.widget<Launcher>(find.byType(Launcher));
    expect(launcher.stream, isNotNull);
    // The launcher's list follows the shared stream's gallery topic.
    final aid = rig.api.seedArtifact('Runs', {'index.html': _page});
    rig.api.emit('version', {'artifact_id': aid});
    await tester.pumpAndSettle();
    expect(find.text('Runs'), findsOneWidget);
  });

  testWidgets('drafts a previous run left are deleted once the daemon is up', (
    tester,
  ) async {
    final r = _Rig(key: 'sk-ant-x');
    await r.api.createDraft(contract: appContract, title: 'Draft', files: {'index.html': _page});
    await pumpApp(tester, r);
    await up(tester);
    for (var i = 0; i < 20 && (await r.api.listDrafts()).isNotEmpty; i++) {
      await tester.pump(const Duration(milliseconds: 50));
    }
    expect(await r.api.listDrafts(), isEmpty);
    expect(r.api.callNames, contains('deleteDraft'));
  });

  group("the agent's questions", () {
    const units = [
      {
        'question': 'Which unit should distances use?',
        'header': 'Units',
        'options': [
          {'label': 'km', 'description': ''},
          {'label': 'mi', 'description': ''},
        ],
      },
    ];

    Future<String> ask(WidgetTester tester, {String? about}) async {
      _stillMotion(tester);
      final s = await rig.api.registerAppSession(installId: 'i', pid: 1);
      final r = await rig.api.askQuestion(s.id, units, artifactId: about);
      await tester.pumpAndSettle();
      return r.question.id;
    }

    final sheet = find.byType(QuestionsSheetView);

    /// The questions the sheet shows, in order.
    List<String> cards(WidgetTester tester) => [
      for (final c in tester.widgetList<QuestionCard>(
        find.byType(QuestionCard),
      ))
        c.question.id,
    ];

    /// Closes the sheet as back does.
    Future<void> close(WidgetTester tester) async {
      await tester.binding.handlePopRoute();
      await tester.pumpAndSettle();
    }

    testWidgets('a question about no app opens the questions sheet; it '
        'closes once answered', (tester) async {
      await pumpApp(tester, _Rig(key: 'sk-ant-x'));
      await up(tester);
      final qid = await ask(tester);
      expect(sheet, findsOneWidget);
      expect(cards(tester), [qid]);
      await rig.api.answerQuestion(qid, [
        const QuestionAnswer(selected: ['km']).toJson(),
      ]);
      await tester.pumpAndSettle();
      expect(sheet, findsNothing);
    });

    testWidgets("a question about the open app is the app screen's; one "
        "about another app is told in a toast whose View opens the sheet", (
      tester,
    ) async {
      await pumpApp(tester, _Rig(key: 'sk-ant-x'));
      await up(tester);
      final aid = rig.api.seedArtifact('Runs', {'index.html': _page});
      final other = rig.api.seedArtifact('Log', {'index.html': _page});
      await openApp(tester, aid);
      await ask(tester, about: aid);
      expect(sheet, findsNothing);
      expect(find.text('Log has a question'), findsNothing);
      final qid = await ask(tester, about: other);
      expect(sheet, findsNothing);
      expect(find.text('Log has a question'), findsOneWidget);
      await tester.tap(find.text('View'));
      await tester.pumpAndSettle();
      expect(sheet, findsOneWidget);
      expect(cards(tester), [qid], reason: 'only Log’s questions');
    });

    testWidgets('questions asked while the sheet shows join it, and are not '
        'shown again once it closes; one answered meanwhile leaves it', (
      tester,
    ) async {
      await pumpApp(tester, _Rig(key: 'sk-ant-x'));
      await up(tester);
      final a = await ask(tester);
      final b = await ask(tester);
      final c = await ask(tester);
      expect(cards(tester), [a, b, c]);
      await rig.api.answerQuestion(b, [
        const QuestionAnswer(selected: ['mi']).toJson(),
      ]);
      await tester.pumpAndSettle();
      expect(cards(tester), [a, c]);
      await close(tester);
      expect(sheet, findsNothing);
    });

    testWidgets('a question about another app waits for the sheet, and '
        'shows in its own once it closes', (tester) async {
      await pumpApp(tester, _Rig(key: 'sk-ant-x'));
      await up(tester);
      final other = rig.api.seedArtifact('Log', {'index.html': _page});
      final a = await ask(tester);
      final b = await ask(tester, about: other);
      expect(cards(tester), [a]);
      await close(tester);
      expect(sheet, findsOneWidget);
      expect(cards(tester), [b]);
      await close(tester);
      expect(sheet, findsNothing);
    });

    testWidgets('a queued question the daemon withdrew without a stream event '
        'is dropped on the questions resync', (tester) async {
      await pumpApp(tester, _Rig(key: 'sk-ant-x'));
      await up(tester);
      final other = rig.api.seedArtifact('Log', {'index.html': _page});
      final a = await ask(tester);
      final b = await ask(tester, about: other);
      expect(cards(tester), [a]);
      rig.api.withdrawUnannounced(b);
      rig.api.emitStream(
        const StreamEvent(
          topic: 'questions',
          type: 'resync',
          data: {'topic': 'questions', 'reason': 'reconnect'},
        ),
      );
      await tester.pumpAndSettle();
      await close(tester);
      expect(sheet, findsNothing);
    });

    testWidgets('a question that lands while the recheck is in flight is '
        'kept', (tester) async {
      await pumpApp(tester, _Rig(key: 'sk-ant-x'));
      await up(tester);
      final other = rig.api.seedArtifact('Log', {'index.html': _page});
      final a = await ask(tester);
      final gate = Completer<void>();
      rig.api.holdQuestions = gate.future;
      rig.api.emitStream(
        const StreamEvent(
          topic: 'questions',
          type: 'resync',
          data: {'topic': 'questions', 'reason': 'reconnect'},
        ),
      );
      await tester.pump();
      final b = await ask(tester, about: other);
      rig.api.holdQuestions = null;
      gate.complete();
      await tester.pumpAndSettle();
      expect(cards(tester), [a]);
      await close(tester);
      expect(sheet, findsOneWidget);
      expect(cards(tester), [b]);
    });

    testWidgets('a question in the inbox opens the sheet', (tester) async {
      await pumpApp(tester, _Rig(key: 'sk-ant-x'));
      await up(tester);
      final qid = await ask(tester);
      await close(tester);
      expect(sheet, findsNothing);
      final launcher = tester.widget<Launcher>(find.byType(Launcher));
      launcher.onOpenQuestion!(qid);
      await tester.pumpAndSettle();
      expect(sheet, findsOneWidget);
      expect(cards(tester), [qid]);
    });
  });

  testWidgets('an inbox reply opens its app at the thread once the shell '
      'lists it, and its thread page at the reply; a version item at that '
      'version', (tester) async {
    await pumpApp(tester, _Rig(key: 'sk-ant-x'));
    await up(tester);
    final aid = rig.api.seedArtifact('Runs', {'index.html': _page});
    final launcher = tester.widget<Launcher>(find.byType(Launcher));

    launcher.onOpenTarget!(aid, thread: 't1', comment: 'c7');
    await pumpRoute(tester);
    final page = rig.surfaces.last;
    expect(find.byType(ThreadDetail), findsNothing);
    page.push(Ready(artifact: aid, version: 2, latest: 2, file: 'index.html'));
    await tester.pump();
    expect(page.js, isNot(contains(const OpenThread('t1').toJs())));
    await pumpRoute(tester);
    final detail = tester.widget<ThreadDetail>(find.byType(ThreadDetail));
    expect((detail.tid, detail.focusComment), ('t1', 'c7'));
    ThreadSummary thread(String id) => ThreadSummary(
      id: id,
      status: 'open',
      summary: 'Bigger',
      sent: true,
      comments: 2,
      version: 1,
    );
    page.push(ThreadsMsg([thread('t0')]));
    await tester.pump();
    expect(page.js, isNot(contains(const OpenThread('t1').toJs())));
    page.push(ThreadsMsg([thread('t0'), thread('t1')]));
    page.push(ThreadsMsg([thread('t0'), thread('t1')]));
    await tester.pump();
    expect(
      page.js.where((j) => j == const OpenThread('t1').toJs()),
      hasLength(1),
    );

    await tester.binding.handlePopRoute();
    await pumpRoute(tester);
    expect(find.byType(ThreadDetail), findsNothing);
    await tester.binding.handlePopRoute();
    await pumpRoute(tester);
    launcher.onOpenTarget!(aid, version: 1);
    await pumpRoute(tester);
    final again = rig.surfaces.last;
    expect(again, isNot(same(page)));
    again.push(Ready(artifact: aid, version: 2, latest: 2, file: 'index.html'));
    await tester.pump();
    expect(again.js, contains(const LoadVersion(1).toJs()));
  });

  testWidgets("an app screen gets the notice; the bar's Voice is kept", (
    tester,
  ) async {
    final r = _Rig(key: 'sk-ant-x', notice: FakeAppNotice());
    await pumpApp(tester, r);
    await up(tester);
    final aid = rig.api.seedArtifact('Runs', {'index.html': _page});
    await openApp(tester, aid);
    final screen = tester.widget<AppScreen>(find.byType(AppScreen));
    expect(screen.notice, isNotNull);
    screen.onDictateChanged!(false);
    await tester.pump();
    final saved = jsonDecode(
      File('${r.dir.path}/settings.json').readAsStringSync(),
    );
    expect(saved, containsPair('dictate_comments', false));
  });

  testWidgets('without a notice (macOS) the app screen has none', (
    tester,
  ) async {
    await pumpApp(tester, _Rig(key: 'sk-ant-x'));
    await up(tester);
    final aid = rig.api.seedArtifact('Runs', {'index.html': _page});
    await openApp(tester, aid);
    final screen = tester.widget<AppScreen>(find.byType(AppScreen));
    expect(screen.notice, isNull);
  });

  testWidgets("the notice's actions reach the app on top; another app's open "
      'it first; the body brings its app back to the top', (tester) async {
    final notice = FakeAppNotice();
    await pumpApp(tester, _Rig(key: 'sk-ant-x', notice: notice));
    expect(notice.calls, ['clear'], reason: 'a stale notice goes at launch');
    await up(tester);
    final runs = rig.api.seedArtifact('Runs', {'index.html': _page});
    final notes = rig.api.seedArtifact('Notes', {'index.html': _page});
    await openApp(tester, runs);
    expect(notice.shown, '$runs Runs');

    notice.tap(runs, AppAction.threads);
    await tester.pumpAndSettle();
    expect(find.byKey(const ValueKey('app-panel')), findsOneWidget);
    await tester.binding.handlePopRoute();
    await tester.pumpAndSettle();

    notice.tap(notes, AppAction.comment);
    await pumpRoute(tester);
    final top = tester
        .widgetList<AppScreen>(find.byType(AppScreen, skipOffstage: false))
        .last;
    expect(top.aid, notes);
    expect(top.initialAction, AppAction.comment);
    rig.surfaces.last.push(
      Ready(artifact: notes, version: 1, latest: 1, file: 'index.html'),
    );
    await tester.pumpAndSettle();
    // The cover's mark showed while the route came in: its breath ends.
    await tester.pump(AppCover.markHold);
    expect(find.byKey(const ValueKey('comment-bar')), findsOneWidget);
    expect(notice.shown, '$notes Notes');

    // A page over the app: the notice's body brings the app back.
    unawaited(
      tester
          .state<NavigatorState>(find.byType(Navigator))
          .push(MaterialPageRoute<void>(builder: (_) => const Text('over'))),
    );
    await tester.pumpAndSettle();
    expect(notice.shown, isNull);
    notice.tap(notes, AppAction.open);
    await tester.pumpAndSettle();
    expect(find.text('over'), findsNothing);
    expect(notice.shown, '$notes Notes');
    expect(
      tester.widgetList(find.byType(AppScreen, skipOffstage: false)),
      hasLength(2),
      reason: 'not opened again',
    );
  });

  testWidgets('a notice tap that launched Clax acts once the daemon is up', (
    tester,
  ) async {
    final notice = FakeAppNotice();
    final r = _Rig(key: 'sk-ant-x', notice: notice);
    final aid = r.api.seedArtifact('Runs', {'index.html': _page});
    notice.launch = AppNoticeTap(aid, AppAction.threads);
    await pumpApp(tester, r);
    expect(find.byType(AppScreen), findsNothing);
    // The app opens as the daemon comes up; its cover spins meanwhile.
    rig.coreHost.set(const CoreReady());
    await pumpRoute(tester);
    final screen = tester.widget<AppScreen>(find.byType(AppScreen));
    expect(screen.aid, aid);
    expect(screen.initialAction, AppAction.threads);
  });

  group('the comment intent', () {
    testWidgets('enters comment mode on the app on top', (tester) async {
      final intents = FakeIntents();
      await pumpApp(tester, _Rig(key: 'sk-ant-x', intents: intents));
      await up(tester);
      final runs = rig.api.seedArtifact('Runs', {'index.html': _page});
      await openApp(tester, runs);
      expect(find.byKey(const ValueKey('comment-bar')), findsNothing);

      intents.run('comment');
      await tester.pumpAndSettle();
      // The cover's mark showed while the route came in: its breath ends.
      await tester.pump(AppCover.markHold);
      expect(find.byKey(const ValueKey('comment-bar')), findsOneWidget);
      expect(
        tester.widgetList(find.byType(AppScreen, skipOffstage: false)),
        hasLength(1),
        reason: 'not opened again',
      );
    });

    testWidgets('with Home on top opens the app used last, then enters its '
        'comment mode', (tester) async {
      final intents = FakeIntents();
      await pumpApp(tester, _Rig(key: 'sk-ant-x', intents: intents));
      await up(tester);
      final runs = rig.api.seedArtifact('Runs', {'index.html': _page});
      await openApp(tester, runs);
      await tester.binding.handlePopRoute();
      await tester.pumpAndSettle();
      expect(find.byType(AppScreen), findsNothing);
      // A newer app than the one used last.
      rig.api.seedArtifact('Notes', {'index.html': _page});

      intents.run('comment');
      await pumpRoute(tester);
      final screen = tester.widget<AppScreen>(find.byType(AppScreen));
      expect(screen.aid, runs);
      expect(screen.initialAction, AppAction.comment);
      rig.surfaces.last.push(
        Ready(artifact: runs, version: 1, latest: 1, file: 'index.html'),
      );
      await tester.pumpAndSettle();
      // The cover's mark showed while the route came in: its breath ends.
      await tester.pump(AppCover.markHold);
      expect(find.byKey(const ValueKey('comment-bar')), findsOneWidget);
    });

    testWidgets('that launched Clax opens the newest app once the daemon is '
        'up', (tester) async {
      final intents = FakeIntents()..launch = ['comment'];
      final r = _Rig(key: 'sk-ant-x', intents: intents);
      final aid = r.api.seedArtifact('Runs', {'index.html': _page});
      await pumpApp(tester, r);
      expect(find.byType(AppScreen), findsNothing);
      rig.coreHost.set(const CoreReady());
      await pumpRoute(tester);
      final screen = tester.widget<AppScreen>(find.byType(AppScreen));
      expect(screen.aid, aid);
      expect(screen.initialAction, AppAction.comment);
    });

    testWidgets('with no app yet says so, and an unknown intent does '
        'nothing', (tester) async {
      final intents = FakeIntents();
      await pumpApp(tester, _Rig(key: 'sk-ant-x', intents: intents));
      await up(tester);
      intents.run('unknown');
      await tester.pumpAndSettle();
      expect(find.byType(SnackBar), findsNothing);
      intents.run('comment');
      await tester.pumpAndSettle();
      expect(find.byType(AppScreen), findsNothing);
      expect(find.text('No app to comment on yet'), findsOneWidget);
    });
  });

  group('app shortcuts and intents', () {
    testWidgets('cold-start open:<aid> opens that app once the core is up', (
      tester,
    ) async {
      final intents = FakeIntents();
      final r = _Rig(key: 'sk-ant-x', intents: intents);
      final aid = r.api.seedArtifact('Runs', {'index.html': _page});
      intents.launch = [Intents.open(aid)];
      await pumpApp(tester, r);
      expect(find.byType(AppScreen), findsNothing);
      rig.coreHost.set(const CoreReady());
      await pumpRoute(tester);
      final screen = tester.widget<AppScreen>(find.byType(AppScreen));
      expect(screen.aid, aid);
    });

    testWidgets(
      'warm-start open:<aid> brings an already-open app to front and swaps '
      'cleanly to another app',
      (tester) async {
        final intents = FakeIntents();
        await pumpApp(tester, _Rig(key: 'sk-ant-x', intents: intents));
        await up(tester);
        final runs = rig.api.seedArtifact('Runs', {'index.html': _page});
        final notes = rig.api.seedArtifact('Notes', {'index.html': _page});

        intents.run(Intents.open(runs));
        await pumpRoute(tester);
        expect(tester.widget<AppScreen>(find.byType(AppScreen)).aid, runs);

        // Running the same shortcut again does not duplicate AppScreen.
        intents.run(Intents.open(runs));
        await pumpRoute(tester);
        expect(
          tester.widgetList(find.byType(AppScreen, skipOffstage: false)),
          hasLength(1),
        );

        // Opening a different app pops the first app back to Home first.
        intents.run('clax:open/$notes');
        await pumpRoute(tester);
        final screens = tester
            .widgetList<AppScreen>(find.byType(AppScreen, skipOffstage: false))
            .toList();
        expect(screens, hasLength(1));
        expect(screens.single.aid, notes);
      },
    );

    testWidgets(
      'open:<deleted> falls back to Home, shows a toast, and resyncs shortcuts',
      (tester) async {
        final intents = FakeIntents();
        final shortcuts = FakeAppShortcuts();
        await pumpApp(
          tester,
          _Rig(key: 'sk-ant-x', intents: intents, shortcuts: shortcuts),
        );
        await up(tester);
        final runs = rig.api.seedArtifact('Runs', {'index.html': _page});
        await openApp(tester, runs);
        final syncsBefore = shortcuts.synced.length;

        intents.run('open:zzzzzzzzzzzz');
        await tester.pumpAndSettle();
        expect(find.byType(AppScreen), findsNothing);
        expect(find.text('That app was deleted'), findsOneWidget);
        expect(shortcuts.synced.length, greaterThan(syncsBefore));
      },
    );

    testWidgets(
      'cold-start and warm-start new intent opens NewSheet without stacking '
      'duplicates',
      (tester) async {
        final intents = FakeIntents()..launch = [Intents.newApp];
        await pumpApp(tester, _Rig(key: 'sk-ant-x', intents: intents));
        rig.coreHost.set(const CoreReady());
        await tester.pumpAndSettle();
        expect(find.byType(NewSheet), findsOneWidget);

        // Triggering again while open must not stack a second NewSheet.
        intents.run('clax:new');
        await tester.pumpAndSettle();
        expect(find.byType(NewSheet), findsOneWidget);

        // Dismiss, then trigger warm-start.
        await tester.binding.handlePopRoute();
        await tester.pumpAndSettle();
        expect(find.byType(NewSheet), findsNothing);

        intents.run(Intents.newApp);
        await tester.pumpAndSettle();
        expect(find.byType(NewSheet), findsOneWidget);
      },
    );

    testWidgets('dynamic shortcuts sync in AppRoot as apps are added and deleted', (
      tester,
    ) async {
      final shortcuts = FakeAppShortcuts();
      final r = _Rig(key: 'sk-ant-x', shortcuts: shortcuts);
      final runs = r.api.seedArtifact('Runs', {'index.html': _page});
      await pumpApp(tester, r);
      await up(tester);
      expect(shortcuts.synced, isNotEmpty);
      expect(shortcuts.synced.last.map((i) => i.id), [runs]);

      await rig.api.registerAppSession(installId: 'install', pid: 42);
      final created = await rig.api.createArtifact(
        PublishRequest(title: 'Budget', files: {'index.html': _page}),
      );
      await tester.pumpAndSettle();
      expect(
        shortcuts.synced.last.map((i) => i.id),
        containsAll([runs, created.artifact.id]),
      );

      await rig.api.deleteArtifact(created.artifact.id);
      await tester.pumpAndSettle();
      expect(shortcuts.synced.last.map((i) => i.id), [runs]);
    });
  });

  testWidgets('a WebViewInspector is kept in the root, under the app, and '
      'warmed as the core opens', (tester) async {
    await pumpApp(tester, _Rig(key: 'sk-ant-x', webInspector: true));
    await up(tester);
    expect(find.byType(InspectorHost), findsOneWidget);
    // Warmed as the core opened, before any render.
    expect(rig.inspectorSurfaces.single.loads.single.path, '/a/000000000000');
    expect(find.text('New app'), findsOneWidget);
    expect(
      find.ancestor(
        of: find.byType(Launcher),
        matching: find.byType(InspectorHost),
      ),
      findsOneWidget,
    );
  });

  test('the backend follows the settings, and Claude Code only where it '
      'runs', () {
    final scratch = Directory.systemTemp.createTempSync('backend-');
    addTearDown(() => scratch.deleteSync(recursive: true));
    AgentBackend pick(String backend, {required bool cli}) => chooseBackend(
      AppSettings(backend: backend),
      _Key(),
      cliSupported: cli,
      scratch: scratch,
    );
    expect(pick(backendMessagesApi, cli: true).name, backendMessagesApi);
    expect(pick(backendClaudeCli, cli: true).name, backendClaudeCli);
    expect(pick(backendClaudeCli, cli: false).name, backendMessagesApi);
  });

  test('the tool loop runs on the Messages API, or a scripted runner, with '
      'an inspector; Claude Code and a missing inspector take the single '
      'call', () {
    final scratch = Directory.systemTemp.createTempSync('backend-');
    addTearDown(() => scratch.deleteSync(recursive: true));
    final inspector = WebViewInspector(surface: (_) => FakeAppSurface());
    AgentBackend pick(String backend) => chooseBackend(
      AppSettings(backend: backend),
      _Key('sk-ant-x'),
      cliSupported: true,
      scratch: scratch,
    );
    final api = pick(backendMessagesApi);
    final cli = pick(backendClaudeCli);
    expect(usesToolLoop(api, inspector: inspector), isTrue);
    expect(usesToolLoop(cli, inspector: inspector), isFalse);
    expect(usesToolLoop(api, inspector: null), isFalse);
    expect(
      usesToolLoop(
        HeldBackend([], name: backendMessagesApi),
        inspector: inspector,
        runner: () => throw StateError('unused'),
      ),
      isTrue,
    );
  });

  test('a scripted agent file reads results and errors', () {
    final script = readAgentScript('''
      [{"reply": "Made it.", "title": "Runs", "files": [{"path": "index.html",
        "content": "<h1>Runs</h1>"}], "edits": [], "removed": [], "db": [],
        "capabilities_json": "{\\"db\\": {}}", "resolve": false},
       {"error": "The model is busy"}]''');
    expect(script, hasLength(2));
    expect((script[0] as EditResult).title, 'Runs');
    expect((script[0] as EditResult).capabilities, {'db': <String, Object?>{}});
    expect((script[1] as AgentError).message, 'The model is busy');
    expect(() => readAgentScript('{}'), throwsFormatException);
  });
}

