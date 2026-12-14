/// The app's services over a scratch directory for the macOS integration
/// tests, with the real embedded core (the bundle's
/// `Contents/Frameworks/libclax_embed.dylib`) opened by a [CoreHost], the
/// real client over it, the scheme's WebViews, and what a test reads back.
///
/// Everything lives in a scratch directory, `--dart-define=CLAX_F10_DIR=<dir>`
/// (made under it) or the system temporary directory, removed after a
/// pass; the core is closed by the rig.
library;

import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:clax_app/agent/backend.dart';
import 'package:clax_app/agent/inspector.dart';
import 'package:clax_app/agent/ledger.dart';
import 'package:clax_app/agent/prompt.dart';
import 'package:clax_app/agent/runner.dart';
import 'package:clax_app/agent/timings.dart';
import 'package:clax_app/app.dart';
import 'package:clax_app/clax/api.dart';
import 'package:clax_app/clax/http_api.dart';
import 'package:clax_app/core/core_client.dart';
import 'package:clax_app/core/core_host.dart';
import 'package:clax_app/core/core_transport.dart';
import 'package:clax_app/core/frame.dart';
import 'package:clax_app/core/origins.dart';
import 'package:clax_app/core/scheme_worker.dart';
import 'package:clax_app/home/home_install.dart';
import 'package:clax_app/platform/clock.dart';
import 'package:clax_app/platform/secure_key.dart';
import 'package:clax_app/platform/settings_store.dart';
import 'package:clax_app/platform/timings.dart';
import 'package:clax_app/platform/voice.dart';
import 'package:clax_app/ui/app_screen.dart';
import 'package:clax_app/ui/host_protocol.dart';
import 'package:clax_app/ui/webview_surface.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:webview_flutter/webview_flutter.dart';

import 'newer.dart';

const _scratchParent = String.fromEnvironment('CLAX_F10_DIR');

/// The debug Runner's test input (`macos/Runner/MainFlutterWindow.swift`).
const _input = MethodChannel('dev.empathic.clax/test-input');

/// The hang guard on each step ([Rig.until], [Rig.untilShellAge],
/// [closeCore]): it ends a step that never happens, with the screen's and
/// the shell's state in its failure, and never decides whether one passes.
/// A loaded machine has taken longer than 45 s for steps that then happened
/// (a version landing, the composer, the launcher), so a step may take some
/// minutes; this sits under the tests' own 5 minute `Timeout`, so a stuck
/// step early in a test fails here, with that report, rather than there.
const _cap = Duration(minutes: 3);

/// The app's page: the WebView in the app screen, not the inspector's.
final _appWeb = find.descendant(
  of: find.byType(AppScreen),
  matching: find.byType(WebViewWidget),
);

/// Past the shell stream's hidden threshold (`HIDDEN_MS`, 30 s).
const pastHidden = Duration(seconds: 35);

class _Key implements SecureKey {
  @override
  Future<String?> read() async => null;

  @override
  Future<void> write(String? key) async {}
}

class _NoVoice implements VoiceInput {
  @override
  Future<VoiceAvailability> availability() async =>
      const VoiceUnsupported('not in the integration test');

  @override
  Stream<VoiceResult> listen({String? locale}) => const Stream.empty();

  @override
  Future<void> stop() async {}

  @override
  Future<bool> openPermissionSettings() async => false;
}

/// The app's services over a scratch directory, and what the test reads
/// back: the shell's messages from every surface, the defended timings,
/// and a client of the core.
class Rig {
  Rig._(
    this.dir,
    this.core,
    this.backend,
    this.timingsFile, {
    this.runner,
    this.inspector,
    this.runClock,
    this.homeApp = false,
  });

  /// A rig whose runs take [backend]; with [runner] and [inspector], the
  /// tool loop on that runner, rendering in that inspector (whose surfaces
  /// are [coreSurface]s), its runs' budgets and render limits on
  /// [runClock] when given (`AppServices.runClock`). With [homeApp] the
  /// app installs the home app it ships and shows it at Home, as the
  /// released app does.
  static Future<Rig> create({
    required AgentBackend backend,
    AgentRunner Function()? runner,
    Inspector? inspector,
    Clock? runClock,
    bool homeApp = false,
  }) async {
    final Directory dir;
    if (_scratchParent.isEmpty) {
      dir = await Directory.systemTemp.createTemp('clax-f10-');
    } else {
      final parent = Directory(_scratchParent)..createSync(recursive: true);
      dir = await parent.createTemp('run-');
    }
    final home = Directory('${dir.path}/clax-home')..createSync();
    File('${dir.path}/settings.json')
        .writeAsStringSync(jsonEncode({'dictate_comments': false}));
    final core = CoreHost(
      home: home.path,
      supportDir: dir.path,
      origins: origins,
      apiKey: () async => null,
    )..open();
    final rig = Rig._(
      dir,
      core,
      backend,
      File('${dir.path}/timings.jsonl'),
      runner: runner,
      inspector: inspector,
      runClock: runClock,
      homeApp: homeApp,
    );
    rig._lifecycleListener;
    return rig;
  }

  final Directory dir;
  /// The origins the app's WebViews load from.
  static final origins = AppOrigins.forPlatform();

  final CoreHost core;
  final AgentBackend backend;
  final AgentRunner Function()? runner;
  final Inspector? inspector;
  final Clock? runClock;
  final bool homeApp;
  final File timingsFile;

  /// The app's timings, which write [timingsFile].
  late final appTimings = FileTimings(timingsFile);

  /// Every message the shell posted, on every app surface, in order.
  final messages = <HostMessage>[];

  /// The app's lifecycle states since the rig was made, with the seconds
  /// since then (an occluded macOS window reports `hidden`).
  final lifecycle = <String>[];
  // ignore: timing_wall_clock -- the lifecycle log's time origin; it decides nothing
  final _born = DateTime.now();
  late final _lifecycleListener = AppLifecycleListener(
    onStateChange: (s) => lifecycle.add(
      // ignore: timing_wall_clock -- a time in the lifecycle log; it decides nothing
      '${s.name}@${DateTime.now().difference(_born).inMilliseconds / 1000}',
    ),
  );
  final _subs = <StreamSubscription<HostMessage>>[];
  WebViewAppSurface? surface;

  late final api = HttpClaxApi.over(CoreTransport(core.calls));

  /// A WebView surface on the core, as the app makes one.
  static WebViewAppSurface coreSurface(SchemeWorker schemes) =>
      WebViewAppSurface(
        base: Uri.parse(origins.shell),
        schemes: schemes,
        origins: origins,
      );

  /// The scheme worker the rig's surfaces load through, as the app's do.
  late final schemes = SchemeWorker.start(
    coreHandle: core.handle,
    origins: origins,
    cacheDir: '${dir.path}/scheme-cache',
  );

  late final services = AppServices(
    core: core,
    api: (_) => HttpClaxApi.over(schemes.transport()),
    backend: (settings, key) => backend,
    voice: _NoVoice(),
    settings: SettingsStore(File('${dir.path}/settings.json')),
    key: _Key(),
    timings: appTimings,
    agentTimings: FileTimings(File('${dir.path}/agent-timings.jsonl')),
    surface: () {
      final s = coreSurface(schemes);
      surface = s;
      _subs.add(s.messages.listen(messages.add));
      return s;
    },
    installId: 'f10-integration',
    supportDir: dir.path,
    prompts: PromptBuilder(rootBundle),
    ledger: FileChangeLedger(File('${dir.path}/change-ledger.json')),
    inspector: inspector,
    runner: runner,
    runClock: runClock,
    shippedHome: homeApp ? AssetShippedHome() : null,
  );

  /// The records of the defended number [name], oldest first, as the
  /// app's timings file holds them.
  List<TimingRecord> timings(String name) => [
    for (final r in appTimings.recent(1 << 20).reversed)
      if (r.name == name) r,
  ];

  Future<ThreadView> thread(String aid, String id) async =>
      (await api.threads(aid)).singleWhere((t) => t.id == id);

  /// Pumps frames until [probe] answers something other than null, false
  /// or a finder that finds nothing, within [_cap]; returns the answer.
  Future<T> until<T>(
    WidgetTester tester,
    String what,
    FutureOr<Object?> Function() probe,
  ) async {
    // ignore: timing_wall_clock -- the hang guard's deadline: it ends a stuck wait, never decides a result
    final end = DateTime.now().add(_cap);
    while (true) {
      await tester.pump();
      Object? v;
      try {
        v = await probe();
      } on ClaxApiError {
        v = null;
      } on StateError {
        v = null;
      }
      final done = switch (v) {
        null || false => false,
        final Finder f => f.evaluate().isNotEmpty,
        _ => true,
      };
      if (done) return v as T;
      // ignore: timing_wall_clock -- the hang guard's deadline: it ends a stuck wait, never decides a result
      if (DateTime.now().isAfter(end)) {
        final shown = [
          for (final e in find.byType(Text).evaluate())
            (e.widget as Text).data ?? '',
        ].where((t) => t.isNotEmpty);
        final keys = {
          for (final e in find.byWidgetPredicate((w) {
            return w.key is ValueKey<String>;
          }).evaluate())
            (e.widget.key! as ValueKey<String>).value,
        };
        fail(
          'timed out waiting for $what; the screen shows $shown, keys $keys; '
          'covering: ${_covers(tester)}; lifecycle $lifecycle; '
          'the shell shows '
          '${await _shellDump()}; '
          'the shell said: ${[for (final m in messages) m.runtimeType]}',
        );
      }
      // ignore: timing_delay -- the poll interval of a condition wait under a hang guard
      await Future<void>.delayed(const Duration(milliseconds: 50));
    }
  }

  /// What covers the screen, for a timeout's report: the app screens, the
  /// dialogs, the sheets and the modal barriers in the tree.
  Map<String, int> _covers(WidgetTester tester) => {
    'AppScreen': find.byType(AppScreen).evaluate().length,
    'Dialog': find
        .byWidgetPredicate((w) => w is Dialog || w is AlertDialog)
        .evaluate()
        .length,
    'BottomSheet': find.byType(BottomSheet).evaluate().length,
    'ModalBarrier': find.byType(ModalBarrier).evaluate().length,
    'WebView': find.byType(WebViewWidget).evaluate().length,
  };

  /// The latest surface's shell document, for a timeout's report: its URL,
  /// whether a prompt dialog is open (and its text), and the body's text.
  Future<String> _shellDump() async {
    final s = surface;
    if (s == null) return 'no surface';
    try {
      final raw = await s
          .evaluate(
            '(function(){var p=document.querySelector(".prompt");'
            'return JSON.stringify({url:location.href,'
            'prompt:p?p.innerText:null,'
            'frame:!!document.querySelector("iframe.frame"),'
            'body:document.body.innerText.slice(0,400)})})()',
          )
          // ignore: timing_short_timeout -- bounds a diagnostic read inside a failure message
          .timeout(const Duration(seconds: 5));
      return '$raw';
    } on Object catch (e) {
      return 'no answer ($e)';
    }
  }

  /// Waits until the shell document has existed for [age], by its own
  /// clock (`performance.now()`), which the embedded shell does not let a
  /// test move.
  Future<void> untilShellAge(WidgetTester tester, Duration age) =>
      until<bool>(tester, 'the shell document $age old', () async {
        final ms = num.parse('${await surface!.evaluate('performance.now()')}');
        return ms >= age.inMilliseconds;
      });

  /// Waits for the shell's latest state to satisfy [test].
  Future<StateMsg> untilState(
    WidgetTester tester,
    String what,
    bool Function(StateMsg s) test,
  ) => until<StateMsg>(tester, what, () {
    final s = messages.whereType<StateMsg>().lastOrNull;
    return s != null && test(s) ? s : null;
  });

  /// Waits for the shell to offer [version] (`newer`) and taps Reload on
  /// the app's New version toast, as the person does to swap it in; a page
  /// that opened on [version] or later (a new shell document) needs none.
  Future<void> reloadNewer(WidgetTester tester, int version) async {
    final seen = await until<NewerSeen>(
      tester,
      'version $version offered or shown',
      () => newerSeen(messages, version),
    );
    if (seen == NewerSeen.shown) return;
    // Tapped once a tap at its centre reaches it: the toast has come in.
    final reload = await until<Finder>(tester, 'the New version toast', () {
      final f = find
          .descendant(
            of: find.byKey(const ValueKey('newer-toast')),
            matching: find.text('Reload'),
          )
          .hitTestable();
      return f.evaluate().isEmpty ? null : f;
    });
    await tester.tap(reload);
    await tester.pump();
  }

  /// A two-finger swipe left across the page.
  Future<void> swipeLeft(WidgetTester tester) async {
    final r = tester.getRect(_appWeb);
    final a = await tester.createGesture(pointer: 7);
    final b = await tester.createGesture(pointer: 8);
    await a.down(r.center.translate(40, -30));
    await b.down(r.center.translate(40, 30));
    for (var i = 1; i <= 5; i++) {
      await a.moveBy(const Offset(-24, 0));
      await b.moveBy(const Offset(-24, 0));
    }
    await a.up();
    await b.up();
    await tester.pump();
  }

  /// Clicks the page's heading (a real click, through the Runner's test
  /// input) to pick it, sends [text] through the host as the app's
  /// composer does; returns the thread the shell sent.
  Future<String> comment(WidgetTester tester, String text) async {
    final before = messages.length;
    final frame = await _frameRect();
    final web = tester.getRect(_appWeb);
    // The heading is the frame's top 96 CSS pixels (sticky).
    final x = web.left + frame.left + 60;
    final y = web.top + frame.top + 48;
    // The press is attested as the app screen's listener attests a finger
    // on the WebView: WebKit gives the shell no pointer arrival for these
    // synthesized events. Its release is not: script run between WebKit's
    // mousedown and mouseup clears the shell's user activation, and the
    // pick is refused.
    await surface!.call(
      AttestPointer(
        pointer: 1,
        phase: PointerPhase.down,
        x: x - web.left,
        y: y - web.top,
        devicePixelRatio: tester.view.devicePixelRatio,
      ),
    );
    final hit = await _input.invokeMethod<bool>('click', {'x': x, 'y': y});
    expect(hit, isTrue, reason: 'no WebView under ($x, $y)');
    await untilState(tester, 'the composer', (s) => s.draft != null);
    // The app's composer: its text as typed, then its Send.
    await surface!.call(SetDraftText(text, composer: true));
    await untilState(tester, 'the typed comment', (s) => s.draft?.text == text);
    await surface!.call(SubmitDraft(text: text));
    final sent = await until<Sent>(
      tester,
      'the shell\'s sent',
      () => messages.skip(before).whereType<Sent>().firstOrNull,
    );
    return sent.thread;
  }

  /// Waits for the shell's consent dialog to arm Allow, then clicks it
  /// with a real click.
  Future<void> clickAllow(WidgetTester tester) async {
    var last = '';
    final Map<String, Object?> at;
    try {
      at = await until<Map<String, Object?>>(tester, 'the consent dialog\'s Allow armed', () async {
        final raw = await surface!.evaluate(
          '(function(){var b=document.querySelector(".prompt button.primary");'
          'if(!b)return "no dialog";if(b.disabled)return "Allow disabled";'
          'var r=b.getBoundingClientRect();'
          'return JSON.stringify({x:r.left+r.width/2,y:r.top+r.height/2})})()',
        );
        last = raw is String ? raw : '$raw';
        return last.startsWith('{')
            ? (jsonDecode(last) as Map).cast<String, Object?>()
            : null;
      });
    } on TestFailure catch (e) {
      throw TestFailure('${e.message} (last seen: $last)');
    }
    final web = tester.getRect(_appWeb);
    final hit = await _input.invokeMethod<bool>('click', {
      'x': web.left + (at['x']! as num).toDouble(),
      'y': web.top + (at['y']! as num).toDouble(),
    });
    expect(hit, isTrue);
    // A click Allow did not take (disarmed, or a press it does not count)
    // leaves the dialog open, and the page waits on it.
    Object? seen;
    try {
      await until(tester, 'the consent dialog to close after Allow', () async {
        seen = await surface!.evaluate(
          '(function(){var p=document.querySelector(".prompt");'
          'if(!p)return "closed";var b=p.querySelector("button.primary");'
          'return JSON.stringify({disabled:b&&b.disabled,'
          'hint:(p.querySelector(".act-hint")||{}).textContent})})()',
        );
        return seen == 'closed';
      });
    } on TestFailure catch (e) {
      throw TestFailure('${e.message} (last seen: $seen)');
    }
  }

  /// `GET /api/artifacts/<aid>/db-grants`: the owner's read grants of [aid].
  Future<List<Map<String, Object?>>> grants(String aid) async {
    final a = await core.calls
        .call(CoreRequest('GET', '/api/artifacts/$aid/db-grants'))
        .answer;
    final res = switch (a) {
      CoreAnswered(:final response) => response,
      CoreUnanswered() => throw TestFailure('db-grants went unanswered: $a'),
    };
    final body = utf8.decode(res.body);
    expect(res.status, 200, reason: body);
    return [
      for (final g in (jsonDecode(body) as Map)['grants'] as List)
        (g as Map).cast<String, Object?>(),
    ];
  }

  /// The content frame's box in the WebView, in CSS pixels.
  Future<Rect> _frameRect() async {
    final raw = await surface!.evaluate(
      'JSON.stringify(document.querySelector("iframe.frame").getBoundingClientRect())',
    );
    final j = (jsonDecode(raw is String ? raw : '$raw') as Map)
        .cast<String, Object?>();
    double n(String k) => (j[k] as num).toDouble();
    return Rect.fromLTWH(n('left'), n('top'), n('width'), n('height'));
  }

  Future<void> close() async {
    _lifecycleListener.dispose();
    for (final s in _subs) {
      await s.cancel();
    }
    api.close();
    schemes.close();
    await closeCore(core);
    if (_scratchParent.isEmpty) {
      try {
        await dir.delete(recursive: true);
      } on FileSystemException {
        // Left for the system to clear.
      }
    }
  }
}

/// The debug Runner's test channel (`macos/Runner/TestChannel.swift`): the
/// app's windows and menus captured and described, and a person's mouse
/// and keys queued as AppKit events. A window is named by its kind
/// (`main`, `settings`, `inbox`); points are in that window's Flutter view,
/// as `tester.getRect` gives them there.
abstract final class MacChrome {
  static const _test = MethodChannel('dev.empathic.clax/test');

  /// Writes a PNG of [window] (the main one by default), with its title
  /// bar, toolbar and what lies over it, to [path]; its size in pixels.
  static Future<Size?> captureWindow(String path, {String? window}) async {
    final r = await _test.invokeMapMethod<String, Object?>('captureWindow', {
      'path': path,
      'window': window,
    });
    return _size(r);
  }

  /// Writes [window] to [path] once two captures in a row are the same,
  /// so animations have ended; its size in pixels.
  static Future<Size> captureSettled(
    WidgetTester tester,
    String path, {
    String? window,
  }) async {
    final scratch = '$path.next';
    List<int>? last;
    // ignore: timing_wall_clock -- the hang guard's deadline: it ends a stuck wait, never decides a result
    final end = DateTime.now().add(_cap);
    // ignore: timing_wall_clock -- the hang guard's deadline: it ends a stuck wait, never decides a result
    while (DateTime.now().isBefore(end)) {
      await tester.pump();
      final size = await captureWindow(scratch, window: window);
      if (size == null) fail('no capture of the ${window ?? 'main'} window');
      final bytes = File(scratch).readAsBytesSync();
      if (last != null && _same(last, bytes)) {
        File(scratch).renameSync(path);
        return size;
      }
      last = bytes;
      // ignore: timing_delay -- the interval between the two captures compared for stillness
      await Future<void>.delayed(const Duration(milliseconds: 60));
    }
    File(scratch).renameSync(path);
    fail('the ${window ?? 'main'} window never held still for $path');
  }

  static bool _same(List<int> a, List<int> b) {
    if (a.length != b.length) return false;
    for (var i = 0; i < a.length; i++) {
      if (a[i] != b[i]) return false;
    }
    return true;
  }

  /// Sets the app's appearance: `aqua`, `darkAqua`, or null for the
  /// system's.
  static Future<void> setAppearance(String? name) =>
      _test.invokeMethod('setAppearance', {'name': name});

  /// The main menu as text: titles, key equivalents, and whether Clax's
  /// own items are enabled.
  static Future<String> describeMenu() async =>
      (await _test.invokeMethod<String>('describeMenu'))!;

  /// Opens the top-level menu [title], writes it to [path] and closes it:
  /// {width, height, blank}, `blank` when the display gave back one flat
  /// colour (a locked or sleeping display); null when it never showed.
  static Future<Map<String, Object?>?> openMenu(String title, String path) =>
      _test.invokeMapMethod<String, Object?>('openMenu', {
        'title': title,
        'path': path,
      });

  /// Chooses [item] in the top-level menu [menu] as a click on it does;
  /// whether it was enabled.
  static Future<bool> chooseMenuItem(String menu, String item) async =>
      await _test.invokeMethod<bool>('chooseMenuItem', {
        'menu': menu,
        'item': item,
      }) ??
      false;

  /// The next menu to open is written to [path] and closed.
  static Future<void> armMenuCapture(String path) =>
      _test.invokeMethod('armMenuCapture', {'path': path});

  /// The armed menu capture, as [openMenu] answers, once it was taken;
  /// null before.
  static Future<Map<String, Object?>?> menuCaptured() =>
      _test.invokeMapMethod<String, Object?>('menuCaptured');

  /// Sends mouse [events] ({type, x, y, window?, clickCount?}; type
  /// `down`, `drag`, `up`, `move`, `rightDown`, `rightUp`) as a person's:
  /// through AppKit's queue while the app is active (`queued`), else to the
  /// views they are for (`direct`); answers which.
  static Future<String> post(List<Map<String, Object?>> events) async {
    final how = await _test.invokeMethod<String>('post', {'events': events});
    expect(how, isNotNull, reason: 'mouse events not sent: $events');
    return how!;
  }

  /// A left click at [p] in [window].
  static Future<String> click(Offset p, {String? window}) => post([
    for (final t in ['move', 'down', 'up'])
      {'type': t, 'x': p.dx, 'y': p.dy, 'window': window},
  ]);

  /// Sends a key down and up, as [post] sends mouse events: [chars] with
  /// [keyCode], and [modifiers] (`cmd`, `shift`, `option`, `control`).
  static Future<String> key(
    String chars,
    int keyCode, {
    List<String> modifiers = const [],
    String? window,
    bool isRepeat = false,
  }) async {
    final how = await _test.invokeMethod<String>('key', {
      'chars': chars,
      'keyCode': keyCode,
      'modifiers': modifiers,
      'window': window,
      'isRepeat': isRepeat,
    });
    expect(how, isNotNull, reason: 'key $chars not sent');
    return how!;
  }

  /// Clicks [window]'s toolbar item, or a group's segment, labelled
  /// [label]; whether it was there and enabled.
  static Future<bool> pressToolbarItem(String label, {String? window}) async =>
      await _test.invokeMethod<bool>('pressToolbarItem', {
        'label': label,
        'window': window,
      }) ??
      false;

  /// [window]'s window buttons and toolbar items, in order: {kind, id,
  /// label, enabled, on}, with x, y, width and height where AppKit gives
  /// the item a view of its own.
  static Future<List<Map<String, Object?>>> toolbar({String? window}) async {
    final list = await _test.invokeListMethod<Object?>('toolbar', {
      'window': window,
    });
    return [for (final e in list ?? const []) (e! as Map).cast()];
  }

  /// [window]'s state: {open, key, main, active, locked, appearance,
  /// firstResponder, x, y, width, height, sheet}.
  static Future<Map<String, Object?>> window({String? window}) async =>
      (await _test.invokeMapMethod<String, Object?>('window', {
        'window': window,
      }))!;

  /// The general pasteboard's text, after writing [text] when given.
  static Future<String?> pasteboard([String? text]) =>
      _test.invokeMethod<String>('pasteboard', {'text': text});

  /// Posts `NSColor.systemColorsDidChangeNotification`.
  static Future<void> colorsChanged() => _test.invokeMethod('colorsChanged');

  static Size? _size(Map<String, Object?>? r) => switch (r) {
    {'width': final num w, 'height': final num h} => Size(
      w.toDouble(),
      h.toDouble(),
    ),
    _ => null,
  };
}

/// Closes [core] and waits for it to say so, at most [_cap].
Future<void> closeCore(CoreHost core) async {
  final state = core.state;
  if (state.value case CoreClosed() || CoreFailed()) return;
  final closed = Completer<void>();
  void on() {
    if (state.value case CoreClosed() || CoreFailed()) {
      if (!closed.isCompleted) closed.complete();
    }
  }

  state.addListener(on);
  core.close();
  try {
    await closed.future.timeout(_cap);
  } finally {
    state.removeListener(on);
  }
}

/// The debug app run as a child process of a test, by its PID: unpacked
/// from its zip (`//apps/clax_app:macos_debug`, which the test's target
/// names in `CLAX_CHILD_APP`), launched with the environment a test
/// gives, its output kept in [log].
final class ChildApp {
  ChildApp._(this.executable, this.log);

  /// The zip the test's target names, resolved from the directory the
  /// test started in.
  static String get zip {
    final z = Platform.environment['CLAX_CHILD_APP'] ?? '';
    if (z.isEmpty) throw StateError('CLAX_CHILD_APP names no app');
    return File(z).absolute.path;
  }

  /// Unpacks [zipPath] into [dir] with `/usr/bin/ditto`, which keeps the
  /// bundle's signature and links.
  static Future<ChildApp> unpack(String zipPath, Directory dir) async {
    final r = await Process.run('/usr/bin/ditto', [
      '-x',
      '-k',
      zipPath,
      dir.path,
    ]);
    if (r.exitCode != 0) {
      throw StateError('ditto could not unpack $zipPath: ${r.stderr}');
    }
    return ChildApp._(
      '${dir.path}/Clax.app/Contents/MacOS/Clax',
      File('${dir.path}/child.log'),
    );
  }

  final String executable;
  final File log;

  /// Starts the app with [env] over this process's environment; its
  /// output is appended to [log].
  Future<Process> launch(Map<String, String> env) async {
    final p = await Process.start(executable, const [], environment: env);
    log.writeAsStringSync(
      '--- launch ${p.pid} with $env\n',
      mode: FileMode.append,
    );
    void keep(List<int> bytes) =>
        log.writeAsBytesSync(bytes, mode: FileMode.append);
    p.stdout.listen(keep);
    p.stderr.listen(keep);
    return p;
  }

  /// Waits until [done] answers true while [p] runs, looking every 100 ms
  /// for at most [cap]; fails when [p] exits first or the cap passes, and
  /// kills [p] by its PID at the cap.
  Future<void> waitFor(
    Process p,
    String what,
    bool Function() done, {
    Duration cap = const Duration(seconds: 120),
  }) async {
    int? exited;
    unawaited(p.exitCode.then((c) => exited = c));
    // ignore: timing_wall_clock -- the hang guard's deadline: it ends a stuck wait, never decides a result
    final end = DateTime.now().add(cap);
    while (!done()) {
      if (exited != null) {
        fail('the app exited ($exited) before $what; its log: $tail');
      }
      // ignore: timing_wall_clock -- the hang guard's deadline: it ends a stuck wait, never decides a result
      if (DateTime.now().isAfter(end)) {
        Process.killPid(p.pid, ProcessSignal.sigkill);
        fail('no $what within ${cap.inSeconds} s; its log: $tail');
      }
      // ignore: timing_delay -- the poll interval of a condition wait under a hang guard
      await Future<void>.delayed(const Duration(milliseconds: 100));
    }
  }

  /// Waits for [p] to exit by itself within [cap]; kills it by its PID
  /// and fails otherwise.
  Future<int> exited(
    Process p, {
    Duration cap = const Duration(seconds: 180),
  }) async {
    try {
      return await p.exitCode.timeout(cap);
    } on TimeoutException {
      Process.killPid(p.pid, ProcessSignal.sigkill);
      fail('the app did not quit within ${cap.inSeconds} s; its log: $tail');
    }
  }

  /// The end of [log], for a failure's report.
  String get tail {
    if (!log.existsSync()) return '(none)';
    final s = log.readAsStringSync();
    return s.length > 4000 ? s.substring(s.length - 4000) : s;
  }
}
