import 'dart:async';

import 'package:clax_app/agent/plan.dart';
import 'package:clax_app/agent/progress.dart';
import 'package:clax_app/agent/timings.dart';
import 'package:clax_app/agent/worker.dart';
import 'package:clax_app/clax/fake_api.dart';
import 'package:clax_app/platform/settings_store.dart';
import 'package:clax_app/ui/app_screen.dart';
import 'package:clax_app/ui/build_plan.dart';
import 'package:clax_app/ui/developer.dart';
import 'package:clax_app/ui/kit/kit.dart';
import 'package:clax_app/ui/host_protocol.dart';
import 'package:clax_app/ui/launcher.dart';
import 'package:clax_app/ui/make_service.dart';
import 'package:clax_app/ui/making_preview.dart';
import 'package:clax_app/ui/making_screen.dart';
import 'package:clax_app/ui/theme.dart';
import 'package:clax_app/ui/working_chip.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

import '../support/fake_surface.dart';
import '../support/fake_voice.dart';

/// The worker's builds, driven by the test.
class FakeBuilds implements BuildControl {
  final _c = StreamController<BuildState>.broadcast(sync: true);
  final states = <String, BuildState>{};
  final calls = <String>[];
  Object? resumeError;

  void emit(BuildState s) {
    states[s.appId] = s;
    _c.add(s);
  }

  @override
  Stream<BuildState> get builds => _c.stream;

  @override
  BuildState? buildOf(String appId) => states[appId];

  @override
  Future<void> stopBuild(String appId) async {
    calls.add('stop $appId');
    emit(BuildState(appId, BuildPhase.stopped));
  }

  @override
  Future<void> resumeBuild(String appId) async {
    calls.add('resume $appId');
    if (resumeError case final err?) throw err;
  }
}

/// A preview that keeps what it loaded.
class _Preview implements PreviewView {
  _Preview(this.loads);

  final List<String> loads;

  @override
  Future<void> loadHtml(String html) async => loads.add(html);

  @override
  Widget build(BuildContext context) => const SizedBox.expand();

  @override
  void dispose() {}
}

/// Plans whose adds fail.
class _BrokenPlans extends PlanStore {
  @override
  Future<PlanFeature> addFeature(
    String appId, {
    required String title,
    String detail = '',
  }) => Future.error(StateError('disk full'));
}

class _NoTimings implements Timings {
  @override
  void start(String name) {}
  @override
  TimingRecord? stop(String name, {Map<String, Object?> extra = const {}}) =>
      null;
  @override
  List<TimingRecord> recent(int n) => const [];
}

const _features = [
  PlanFeature(id: 'f1', title: 'Log a run', status: FeatureStatus.done),
  PlanFeature(
    id: 'f2',
    title: 'Weekly chart',
    detail: 'A bar chart of the week',
    status: FeatureStatus.doing,
  ),
  PlanFeature(id: 'f3', title: 'Export CSV', detail: 'Share the runs'),
  PlanFeature(id: 'f4', title: 'Goals'),
];

Future<void> frames(WidgetTester tester, [int n = 10]) async {
  for (var i = 0; i < n; i++) {
    await tester.pump(const Duration(milliseconds: 50));
  }
}

void phone(WidgetTester tester) {
  tester.view.devicePixelRatio = 3;
  tester.view.physicalSize = const Size(360, 780) * 3;
  addTearDown(tester.view.reset);
}

void main() {
  late PlanStore plans;
  late FakeBuilds control;
  late BuildLink link;

  setUp(() {
    plans = PlanStore();
    control = FakeBuilds();
    link = BuildLink(plans: plans, control: control);
  });

  group('the checklist', () {
    Future<void> pumpList(
      WidgetTester tester,
      String key, {
      bool developer = false,
    }) async {
      phone(tester);
      await tester.pumpWidget(
        MaterialApp(
          theme: claxTheme(Brightness.light, defaultTargetPlatform),
          builder: (context, child) =>
              DeveloperScope(notifier: ValueNotifier(developer), child: child!),
          home: Scaffold(
            body: BuildWatch(
              link: link,
              appId: key,
              builder: (context, plan, state) => BuildPlanPanel(
                plan: plan,
                state: state,
                plans: plans,
                planKey: key,
              ),
            ),
          ),
        ),
      );
      await frames(tester);
    }

    testWidgets('shows each feature with what the agent does now', (
      tester,
    ) async {
      await plans.set('a1', _features);
      control.emit(
        const BuildState(
          'a1',
          BuildPhase.running,
          featureId: 'f2',
          progress: Narration('Drawing the bars'),
        ),
      );
      await pumpList(tester, 'a1');
      expect(find.text('Plan · 1 of 4 done'), findsOneWidget);
      expect(find.text('Building: Weekly chart'), findsOneWidget);
      expect(find.byKey(const ValueKey('feature-narration')), findsOneWidget);
      expect(find.text('Drawing the bars'), findsOneWidget);
      expect(find.text('Share the runs'), findsOneWidget);
    });

    test('the headline says what is building after a colon', () {
      final plan = Plan(
        request: 'a run tracker',
        features: _features,
        updatedAt: DateTime.utc(2026, 10, 19),
      );
      expect(
        buildHeadline(
          plan,
          const BuildState('a1', BuildPhase.running, featureId: 'f2'),
        ),
        'Building: Weekly chart',
      );
      expect(buildHeadline(plan, null), 'Building: Weekly chart');
    });

    for (final developer in [false, true]) {
      testWidgets('the feature being built names its file only with '
          'Developer tools on (developer: $developer)', (tester) async {
        await plans.set('a1', _features);
        control.emit(
          BuildState(
            'a1',
            BuildPhase.running,
            featureId: 'f2',
            progress: toolStarted('str_replace', {'path': 'chart.js'}),
          ),
        );
        await pumpList(tester, 'a1', developer: developer);
        expect(
          find.text(developer ? 'Changing chart.js' : 'Changing the page'),
          findsOneWidget,
        );
        expect(
          find.byWidgetPredicate(
            (w) => w is ClaxMark && w.state == ClaxMarkState.working,
          ),
          findsOneWidget,
          reason: 'the working mark, not a spinner',
        );
        expect(find.byType(CircularProgressIndicator), findsNothing);
      });

      testWidgets('a feature that cannot be added says so in a toast with '
          'Details (developer: $developer)', (tester) async {
        plans = _BrokenPlans();
        link = BuildLink(plans: plans, control: control);
        await pumpList(tester, 'a1', developer: developer);
        await tester.enterText(
          find.byKey(const ValueKey('add-feature-field')),
          'Dark mode',
        );
        await tester.tap(find.byKey(const ValueKey('add-feature-submit')));
        await frames(tester);
        expect(find.text('Couldn’t add it to the plan.'), findsOneWidget);
        expect(find.textContaining('disk full'), findsNothing);
        await tester.tap(find.text('Details'));
        await frames(tester);
        expect(find.textContaining('Something went wrong'), findsOneWidget);
        expect(
          find.textContaining('disk full'),
          developer ? findsOneWidget : findsNothing,
        );
        expect(
          tester
              .widget<TextField>(
                find.byKey(const ValueKey('add-feature-field')),
              )
              .controller
              ?.text,
          'Dark mode',
        );
      });
    }

    testWidgets('adds, edits, drops, takes a drop back and reorders', (
      tester,
    ) async {
      await plans.set('a1', _features);
      await pumpList(tester, 'a1');

      await tester.enterText(
        find.byKey(const ValueKey('add-feature-field')),
        'Dark mode',
      );
      await tester.tap(find.byKey(const ValueKey('add-feature-submit')));
      await frames(tester);
      var p = (await plans.get('a1'))!;
      expect(p.features.last.title, 'Dark mode');
      expect(p.features.last.by, FeatureBy.person);
      expect(find.text('Dark mode'), findsOneWidget);
      expect(find.text('Added by you'), findsOneWidget);
      expect(find.textContaining('you', findRichText: true), findsOneWidget);

      await tester.tap(find.text('Export CSV', findRichText: true));
      await frames(tester);
      await tester.enterText(
        find.byKey(const ValueKey('edit-feature-title')),
        'Export to CSV',
      );
      await tester.tap(find.byKey(const ValueKey('edit-feature-save')));
      await frames(tester);
      p = (await plans.get('a1'))!;
      expect(p.feature('f3')!.title, 'Export to CSV');

      await tester.drag(
        find.text('Goals', findRichText: true),
        const Offset(-500, 0),
      );
      await frames(tester);
      p = (await plans.get('a1'))!;
      expect(p.feature('f4')!.status, FeatureStatus.dropped);

      await tester.tap(find.text('Goals', findRichText: true));
      await frames(tester);
      p = (await plans.get('a1'))!;
      expect(p.feature('f4')!.status, FeatureStatus.todo);

      // Drag Goals' handle above Export to CSV.
      final g = await tester.startGesture(
        tester.getCenter(find.byKey(const ValueKey('reorder-f4'))),
      );
      for (var i = 0; i < 10; i++) {
        await g.moveBy(const Offset(0, -10));
        await tester.pump(const Duration(milliseconds: 20));
      }
      await g.up();
      await frames(tester);
      p = (await plans.get('a1'))!;
      expect([for (final f in p.features) f.id].indexOf('f4'), 2);
    });
  });

  group('the build view', () {
    Future<List<String>> pumpMaking(
      WidgetTester tester, {
      required Completer<String> made,
      required void Function(void Function(MakeUpdate) report) onStart,
    }) async {
      phone(tester);
      final handed = <String>[];
      await tester.pumpWidget(
        MaterialApp(
          theme: claxTheme(Brightness.light, defaultTargetPlatform),
          home: MakingScreen(
            request: 'a run tracker',
            make: (_, _, report) {
              onStart(report);
              return made.future;
            },
            build: link,
            onMade: (_, aid) => handed.add(aid),
          ),
        ),
      );
      await frames(tester);
      return handed;
    }

    testWidgets('shows the plan from the first run, offers Open app once '
        'the first version lands, and follows the build', (tester) async {
      final made = Completer<String>();
      late void Function(MakeUpdate) report;
      final handed = await pumpMaking(
        tester,
        made: made,
        onStart: (r) => report = r,
      );
      expect(find.byKey(const ValueKey('plan-sheet')), findsNothing);

      report(const MakePlanKey('new:1'));
      await frames(tester);
      expect(find.text('Planning the features…'), findsOneWidget);

      await plans.set('new:1', _features);
      await frames(tester);
      expect(find.text('Plan · 1 of 4 done'), findsOneWidget);
      expect(find.text('Cancel'), findsOneWidget);

      await plans.move('new:1', 'a1');
      made.complete('a1');
      await frames(tester);
      expect(handed, isEmpty, reason: 'the build goes on in the build view');
      expect(find.byKey(const ValueKey('open-app')), findsOneWidget);
      expect(find.text('Cancel'), findsNothing);

      control.emit(
        const BuildState(
          'a1',
          BuildPhase.running,
          featureId: 'f2',
          progress: Narration('Drawing the bars'),
        ),
      );
      await frames(tester);
      expect(find.text('Building: Weekly chart'), findsOneWidget);
      expect(find.text('Drawing the bars'), findsWidgets);
      expect(find.byKey(const ValueKey('build-stop')), findsOneWidget);

      await tester.tap(find.byKey(const ValueKey('open-app')));
      await frames(tester);
      expect(handed, ['a1']);
    });

    testWidgets('attached to a running make it catches up with its '
        'narration, plan and page; back leaves the make running, Cancel '
        'stops it', (tester) async {
      phone(tester);
      final made = Completer<String>();
      late void Function(MakeUpdate) report;
      Future<void>? cancelled;
      final makes = MakeService.local((_, c, r) {
        report = r;
        cancelled = c;
        return made.future;
      });
      final s = makes.start('a run tracker');
      // The queue starts its run after the turn that sent it.
      await tester.pump();
      report(const MakePlanKey('new:1'));
      await plans.set('new:1', _features);
      report(const MakeProgress(Narration('Laying out the runs')));
      report(const MakeProgress(PartialFile('index.html', '<h1>Runs</h1>')));
      final loads = <String>[];
      final results = <MakingResult?>[];
      await tester.pumpWidget(
        MaterialApp(
          theme: claxTheme(Brightness.light, defaultTargetPlatform),
          home: Builder(
            builder: (context) => TextButton(
              onPressed: () async => results.add(
                await Navigator.of(context).push<MakingResult>(
                  MaterialPageRoute(
                    builder: (_) => MakingScreen(
                      request: s.request,
                      session: s,
                      build: link,
                      preview: () => _Preview(loads),
                    ),
                  ),
                ),
              ),
              child: const Text('show'),
            ),
          ),
        ),
      );
      await tester.tap(find.text('show'));
      await frames(tester);
      expect(find.text('Laying out the runs'), findsOneWidget);
      expect(find.text('Plan · 1 of 4 done'), findsOneWidget);
      expect(loads, ['<h1>Runs</h1>']);

      await tester.tap(find.byKey(const ValueKey('build-back')));
      await frames(tester);
      expect(results.single, isA<MakingLeft>());
      expect(s.running, isTrue);
      var stopped = false;
      unawaited(cancelled!.then((_) => stopped = true));
      await frames(tester, 40);
      expect(stopped, isFalse);

      await tester.tap(find.text('show'));
      await frames(tester);
      expect(find.text('Laying out the runs'), findsOneWidget);
      await tester.tap(find.text('Cancel'));
      await frames(tester);
      expect(stopped, isTrue);
      expect(makes.makes, isEmpty);
    });

    testWidgets('hands the app over at once when nothing is left to build', (
      tester,
    ) async {
      final made = Completer<String>();
      final handed = await pumpMaking(tester, made: made, onStart: (_) {});
      await plans.set('a1', [
        const PlanFeature(id: 'f1', title: 'Log', status: FeatureStatus.done),
      ]);
      made.complete('a1');
      await frames(tester);
      expect(handed, ['a1']);
    });

    /// The plan sheet's header's top, which rises as the sheet opens.
    double sheetTop(WidgetTester tester) =>
        tester.getRect(find.byKey(const ValueKey('plan-sheet-header'))).top;

    Future<void> pumpPlan(WidgetTester tester, TargetPlatform platform) async {
      phone(tester);
      late void Function(MakeUpdate) report;
      await tester.pumpWidget(
        MaterialApp(
          theme: claxTheme(Brightness.light, platform),
          home: MakingScreen(
            request: 'a run tracker',
            make: (_, _, r) {
              report = r;
              return Completer<String>().future;
            },
            build: link,
            preview: () => _Preview([]),
          ),
        ),
      );
      await frames(tester);
      report(const MakePlanKey('new:1'));
      await plans.set('new:1', _features);
      await frames(tester);
      expect(find.text('Plan · 1 of 4 done'), findsOneWidget);
    }

    for (final platform in [TargetPlatform.macOS, TargetPlatform.android]) {
      testWidgets('on ${platform.name} a mouse click on the plan\'s header '
          'opens the sheet and another closes it', (tester) async {
        debugDefaultTargetPlatformOverride = platform;
        try {
          await pumpPlan(tester, platform);
          final closed = sheetTop(tester);
          await tester.tap(
            find.text('Plan · 1 of 4 done'),
            kind: PointerDeviceKind.mouse,
          );
          await frames(tester);
          final open = sheetTop(tester);
          expect(open, lessThan(closed - 300));
          await tester.tap(
            find.text('Plan · 1 of 4 done'),
            kind: PointerDeviceKind.mouse,
          );
          await frames(tester);
          expect(sheetTop(tester), closed);
        } finally {
          debugDefaultTargetPlatformOverride = null;
        }
      });
    }

    testWidgets('on the Mac the sheet shows a disclosure button, not a '
        'drag handle, and opens by the wheel and a mouse drag', (tester) async {
      debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
      try {
        await pumpPlan(tester, TargetPlatform.macOS);
        final closed = sheetTop(tester);
        final toggle = find.byKey(const ValueKey('plan-sheet-toggle'));
        expect(toggle, findsOneWidget);
        expect(find.byTooltip('Show plan'), findsOneWidget);
        // No 32 x 4 grabber.
        expect(
          find.byWidgetPredicate(
            (w) =>
                w is Container &&
                w.constraints?.maxWidth == 32 &&
                w.constraints?.maxHeight == 4,
          ),
          findsNothing,
        );

        await tester.tap(toggle, kind: PointerDeviceKind.mouse);
        await frames(tester);
        expect(sheetTop(tester), lessThan(closed - 300));
        expect(find.byTooltip('Hide plan'), findsOneWidget);
        await tester.tap(toggle, kind: PointerDeviceKind.mouse);
        await frames(tester);
        expect(sheetTop(tester), closed);

        // The wheel over the header: down opens, up closes.
        final at = tester.getCenter(find.text('Plan · 1 of 4 done'));
        final mouse = TestPointer(1, PointerDeviceKind.mouse);
        await tester.sendEventToBinding(mouse.hover(at));
        await tester.sendEventToBinding(mouse.scroll(const Offset(0, 40)));
        await frames(tester);
        expect(sheetTop(tester), lessThan(closed - 300));
        final up = tester.getCenter(find.text('Plan · 1 of 4 done'));
        await tester.sendEventToBinding(mouse.hover(up));
        await tester.sendEventToBinding(mouse.scroll(const Offset(0, -40)));
        await frames(tester);
        expect(sheetTop(tester), closed);

        // A mouse drags the header up, and the sheet snaps open.
        final drag = await tester.startGesture(
          at,
          kind: PointerDeviceKind.mouse,
        );
        for (var i = 0; i < 10; i++) {
          await drag.moveBy(const Offset(0, -30));
          await tester.pump(const Duration(milliseconds: 16));
        }
        await drag.up();
        await frames(tester);
        expect(sheetTop(tester), lessThan(closed - 300));
      } finally {
        debugDefaultTargetPlatformOverride = null;
      }
    });
  });

  group('over the app', () {
    Future<(FakeAppSurface, String)> pumpApp(WidgetTester tester) async {
      phone(tester);
      final api = FakeClaxApi();
      final aid = api.seedArtifact('Runs', {'index.html': '<h1>Runs</h1>'});
      final surface = FakeAppSurface();
      await plans.set(aid, _features);
      await tester.pumpWidget(
        MaterialApp(
          theme: claxTheme(Brightness.light, defaultTargetPlatform),
          home: AppScreen(
            aid: aid,
            base: Uri.parse('http://127.0.0.1:7999'),
            api: api,
            surface: surface,
            voice: FakeVoice.unsupported('no'),
            settings: AppSettings(),
            timings: _NoTimings(),
            worker: const Stream.empty(),
            build: link,
          ),
        ),
      );
      surface.push(
        Ready(artifact: aid, version: 1, latest: 1, file: 'index.html'),
      );
      await frames(tester);
      return (surface, aid);
    }

    testWidgets('the pill says Building while it goes; its sheet stops it '
        'and a toast says so', (tester) async {
      final (_, aid) = await pumpApp(tester);
      final pill = find.byWidgetPredicate(
        (w) => w is ClaxPill && w.state == ClaxPillState.building,
      );
      expect(pill, findsNothing);

      control.emit(BuildState(aid, BuildPhase.running, featureId: 'f2'));
      await frames(tester);
      expect(pill, findsOneWidget);
      expect(find.text('Building 1/4'), findsOneWidget);

      // It folds to the mark, and opens again when a feature is done.
      await tester.pump(ClaxPill.foldAfter);
      await frames(tester);
      expect(find.text('Building 1/4'), findsNothing);
      control.emit(
        BuildState(
          aid,
          BuildPhase.running,
          featureId: 'f2',
          progress: const Narration('Drawing'),
        ),
      );
      await frames(tester);
      expect(
        find.text('Building 1/4'),
        findsNothing,
        reason: 'progress within a feature does not open it',
      );
      await plans.mark(aid, 'f2', FeatureStatus.done);
      await frames(tester);
      expect(find.text('Building 2/4'), findsOneWidget);
      await tester.pump(ClaxPill.foldAfter);
      await frames(tester);

      await tester.tap(pill);
      await frames(tester, 20);
      expect(find.byKey(const ValueKey('build-sheet')), findsOneWidget);
      expect(find.text('Plan · 2 of 4 done'), findsOneWidget);

      await tester.tap(find.byKey(const ValueKey('build-stop')));
      await frames(tester);
      expect(control.calls, ['stop $aid']);
      expect(find.byKey(const ValueKey('build-resume')), findsOneWidget);
      expect(find.text('Build stopped'), findsWidgets);
      // The sheet says so while it is open; the pill is gone under it.
      expect(pill, findsNothing);
      await tester.pump(const Duration(seconds: 5));
    });

    testWidgets('a toast says the build is done', (tester) async {
      final (_, aid) = await pumpApp(tester);
      control.emit(BuildState(aid, BuildPhase.running, featureId: 'f2'));
      await frames(tester);
      control.emit(BuildState(aid, BuildPhase.done));
      await frames(tester);
      expect(find.byType(ClaxPill), findsOneWidget);
      expect(
        find.byWidgetPredicate((w) => w is ClaxPill && w.state != null),
        findsNothing,
      );
      expect(find.text('Every feature is built'), findsOneWidget);
      await tester.pump(const Duration(seconds: 5));
    });

    testWidgets('Add to plan makes the comment a feature and closes the '
        'composer without sending', (tester) async {
      final (surface, aid) = await pumpApp(tester);
      surface.push(
        const StateMsg(
          commenting: true,
          draft: Draft(
            label: 'h1',
            text: 'Add a dark mode',
            clip: DraftClip.ready,
          ),
          busy: false,
        ),
      );
      await frames(tester);
      await tester.tap(find.byKey(const ValueKey('add-to-plan')));
      await frames(tester);
      final p = (await plans.get(aid))!;
      expect(p.features.last.title, 'Add a dark mode');
      expect(p.features.last.by, FeatureBy.person);
      expect(surface.hostCalls, contains(isA<CancelDraft>()));
      expect(surface.hostCalls, isNot(contains(isA<SubmitDraft>())));
      expect(control.calls, ['resume $aid']);
      expect(find.text('Added “Add a dark mode” to the plan'), findsOneWidget);
      await tester.pump(const Duration(seconds: 5));
    });
  });

  testWidgets('a failed Add to plan keeps the composer and its text', (
    tester,
  ) async {
    plans = _BrokenPlans();
    link = BuildLink(plans: plans, control: control);
    phone(tester);
    final api = FakeClaxApi();
    final aid = api.seedArtifact('Runs', {'index.html': '<h1>Runs</h1>'});
    final surface = FakeAppSurface();
    await tester.pumpWidget(
      MaterialApp(
        home: AppScreen(
          aid: aid,
          base: Uri.parse('http://127.0.0.1:7999'),
          api: api,
          surface: surface,
          voice: FakeVoice.unsupported('no'),
          settings: AppSettings(),
          timings: _NoTimings(),
          worker: const Stream.empty(),
          build: link,
        ),
      ),
    );
    surface
      ..push(Ready(artifact: aid, version: 1, latest: 1, file: 'index.html'))
      ..push(
        const StateMsg(
          commenting: true,
          draft: Draft(label: 'h1', text: 'Dark mode', clip: DraftClip.ready),
          busy: false,
        ),
      );
    await frames(tester);
    await tester.tap(find.byKey(const ValueKey('add-to-plan')));
    await frames(tester);
    expect(surface.hostCalls, isNot(contains(isA<CancelDraft>())));
    expect(find.textContaining('Couldn’t add it to the plan'), findsOneWidget);
    expect(control.calls, isEmpty);
    await tester.pump(const Duration(seconds: 5));
  });

  testWidgets('Retry after a failed first run starts from its plan, the '
      'person\'s edits included', (tester) async {
    phone(tester);
    var n = 0;
    final keys = <String>[];
    final runs = <Completer<String>>[];
    await tester.pumpWidget(
      MaterialApp(
        home: MakingScreen(
          request: 'a run tracker',
          make: (_, _, report) {
            final key = 'new:${++n}';
            keys.add(key);
            report(MakePlanKey(key));
            return (runs..add(Completer<String>())).last.future;
          },
          build: link,
        ),
      ),
    );
    await frames(tester);
    await plans.set('new:1', _features);
    await plans.addFeature('new:1', title: 'Dark mode');
    await frames(tester);
    await plans.remove('new:1');
    runs.first.completeError(StateError('the run failed'));
    await frames(tester);
    await tester.tap(find.text('Retry'));
    await frames(tester);
    expect(keys, ['new:1', 'new:2']);
    final p = (await plans.get('new:2'))!;
    expect(
      [for (final f in p.features) f.title],
      ['Log a run', 'Weekly chart', 'Export CSV', 'Goals', 'Dark mode'],
    );
    expect(await plans.get('new:1'), isNull);
  });

  group('the launcher', () {
    testWidgets('a tile shows its going build, and Inspect shows the plan', (
      tester,
    ) async {
      phone(tester);
      final api = FakeClaxApi();
      final aid = api.seedArtifact('Runs', {'index.html': '<h1>Runs</h1>'});
      await plans.set(aid, _features);
      await tester.pumpWidget(
        MaterialApp(
          home: Launcher(
            api: api,
            open: (_) {},
            make: (_, _, _) async => throw StateError('unused'),
            voice: FakeVoice.unsupported('no'),
            build: link,
          ),
        ),
      );
      await frames(tester);
      expect(find.byKey(const ValueKey('tile-building')), findsNothing);

      control.emit(BuildState(aid, BuildPhase.running, featureId: 'f2'));
      await frames(tester);
      final building = find.byKey(const ValueKey('tile-building'));
      expect(building, findsOneWidget);
      // The icon at full strength, ringed, with "1/4" in a badge: no scrim.
      expect(
        find.descendant(of: building, matching: find.byType(ClaxBadge)),
        findsOneWidget,
      );
      expect(
        find.descendant(of: building, matching: find.text('1/4')),
        findsOneWidget,
      );
      expect(
        find.descendant(
          of: building,
          matching: find.byWidgetPredicate(
            (w) =>
                w is DecoratedBox &&
                w.decoration is BoxDecoration &&
                ((w.decoration as BoxDecoration).color?.a ?? 1) < 1,
          ),
        ),
        findsNothing,
      );

      control.emit(BuildState(aid, BuildPhase.done));
      await frames(tester);
      expect(find.byKey(const ValueKey('tile-building')), findsNothing);

      await tester.longPress(find.text('Runs'));
      await frames(tester);
      expect(find.text('Inspect'), findsOneWidget);
      expect(
        find.byKey(const ValueKey('resume-build')),
        findsNothing,
        reason: 'a finished build has nothing to resume',
      );
      await tester.tapAt(const Offset(10, 10));
      await frames(tester);

      await plans.setStopped(aid, true);
      control.emit(BuildState(aid, BuildPhase.stopped));
      await tester.longPress(find.text('Runs'));
      await frames(tester);
      await tester.tap(find.byKey(const ValueKey('resume-build')));
      await frames(tester);
      expect(control.calls, ['resume $aid']);

      await tester.longPress(find.text('Runs'));
      await frames(tester);
      await tester.tap(find.byKey(const ValueKey('inspect')));
      await frames(tester, 20);
      await tester.ensureVisible(find.widgetWithText(Tab, 'Plan'));
      await frames(tester);
      await tester.tap(find.widgetWithText(Tab, 'Plan'));
      await frames(tester, 20);
      expect(find.text('Weekly chart', findRichText: true), findsOneWidget);
      expect(find.text('Plan · 1 of 4 done'), findsOneWidget);
      expect(find.byKey(const ValueKey('add-feature-field')), findsNothing);
      await tester.tap(find.byKey(const ValueKey('build-resume')));
      await frames(tester);
      expect(control.calls, ['resume $aid', 'resume $aid']);
    });
  });

  group('plan resume & error surfacing', () {
    test('buildHeadline reflects pending items even when state is done', () {
      final donePlan = Plan(
        request: 'r',
        features: const [
          PlanFeature(id: 'f1', title: 'Base', status: FeatureStatus.done),
        ],
        updatedAt: DateTime.utc(2026, 10, 12),
      );
      final addedPlan = Plan(
        request: 'r',
        features: const [
          PlanFeature(id: 'f1', title: 'Base', status: FeatureStatus.done),
          PlanFeature(id: 'f2', title: 'Export'),
        ],
        updatedAt: DateTime.utc(2026, 10, 12),
      );
      final stoppedPlan = addedPlan.copyWith(stopped: true);
      const done = BuildState('a1', BuildPhase.done);

      expect(buildHeadline(donePlan, done), 'Every feature is built');
      expect(buildHeadline(addedPlan, done), 'Up next: Export');
      expect(buildHeadline(stoppedPlan, done), 'Build stopped');
    });

    testWidgets('BuildPlanPanel offers Resume when state is done but plan '
        'has pending todo items', (tester) async {
      var resumed = 0;
      await tester.pumpWidget(
        MaterialApp(
          theme: claxTheme(Brightness.light, TargetPlatform.android),
          home: Scaffold(
            body: BuildPlanPanel(
              plan: Plan(
                request: 'r',
                features: const [
                  PlanFeature(
                    id: 'f1',
                    title: 'Base',
                    status: FeatureStatus.done,
                  ),
                  PlanFeature(id: 'f2', title: 'Export'),
                ],
                updatedAt: DateTime.utc(2026, 10, 12),
              ),
              state: const BuildState('a1', BuildPhase.done),
              handle: false,
              onResume: () => resumed++,
            ),
          ),
        ),
      );
      expect(find.text('Up next: Export'), findsOneWidget);
      expect(find.byKey(const ValueKey('build-resume')), findsOneWidget);
      await tester.tap(find.byKey(const ValueKey('build-resume')));
      expect(resumed, 1);
    });

    testWidgets('PlanChecklist add and restore call onFeatureAdded and show '
        'toast with Details when resuming fails', (tester) async {
      final store = PlanStore();
      await store.set('a1', const [
        PlanFeature(
          id: 'f1',
          title: 'Dropped one',
          status: FeatureStatus.dropped,
          droppedByPerson: true,
        ),
      ]);
      var fail = true;
      var resumeCalls = 0;
      await tester.pumpWidget(
        MaterialApp(
          theme: claxTheme(Brightness.light, TargetPlatform.android),
          home: Scaffold(
            body: StreamBuilder<Plan?>(
              stream: store.watch('a1'),
              builder: (context, snap) => PlanChecklist(
                plan: snap.data,
                state: const BuildState('a1', BuildPhase.done),
                plans: store,
                planKey: 'a1',
                onFeatureAdded: () async {
                  resumeCalls++;
                  if (fail) throw StateError('worker busy');
                },
              ),
            ),
          ),
        ),
      );
      await frames(tester);

      // Adding a feature saves it, clears the field, and shows error toast.
      await tester.enterText(
        find.byKey(const ValueKey('add-feature-field')),
        'Dark mode',
      );
      await tester.tap(find.byKey(const ValueKey('add-feature-submit')));
      await frames(tester);
      expect(resumeCalls, 1);
      expect(
        (await store.get('a1'))!.features.any((f) => f.title == 'Dark mode'),
        isTrue,
      );
      expect(
        tester
            .widget<TextField>(find.byKey(const ValueKey('add-feature-field')))
            .controller!
            .text,
        isEmpty,
      );
      expect(
        find.text('Added to the plan, but couldn’t start the build.'),
        findsOneWidget,
      );
      expect(find.text('Details'), findsOneWidget);
      await tester.pump(const Duration(seconds: 5));

      // Restoring a dropped feature invokes onFeatureAdded and surfaces error.
      await tester.tap(find.text('Dropped one'));
      await frames(tester);
      expect(resumeCalls, 2);
      expect(
        (await store.get('a1'))!.feature('f1')!.status,
        FeatureStatus.todo,
      );
      expect(
        find.text('Restored to the plan, but couldn’t start the build.'),
        findsOneWidget,
      );
      await tester.pump(const Duration(seconds: 5));
      fail = false;
    });

    testWidgets('BuildLink.addToPlan returns resumeError and AppScreen '
        'closes composer while offering Resume toast', (tester) async {
      control.resumeError = StateError('offline');
      final res = await link.addToPlan('direct', 'Offline sync');
      expect(res.feature.title, 'Offline sync');
      expect(res.resumeError, isA<StateError>());

      phone(tester);
      final api = FakeClaxApi();
      final aid = api.seedArtifact('Runs', {'index.html': '<h1>Runs</h1>'});
      final surface = FakeAppSurface();
      await tester.pumpWidget(
        MaterialApp(
          home: AppScreen(
            aid: aid,
            base: Uri.parse('http://127.0.0.1:7999'),
            api: api,
            surface: surface,
            voice: FakeVoice.unsupported('no'),
            settings: AppSettings(),
            timings: _NoTimings(),
            worker: const Stream.empty(),
            build: link,
          ),
        ),
      );
      surface
        ..push(Ready(artifact: aid, version: 1, latest: 1, file: 'index.html'))
        ..push(
          const StateMsg(
            commenting: true,
            draft: Draft(
              label: 'h1',
              text: 'Add a dark mode',
              clip: DraftClip.ready,
            ),
            busy: false,
          ),
        );
      await frames(tester);
      await tester.tap(find.byKey(const ValueKey('add-to-plan')));
      await frames(tester);
      expect(surface.hostCalls, contains(isA<CancelDraft>()));
      expect(
        find.text(
          'Added “Add a dark mode” to the plan, but couldn’t start the build.',
        ),
        findsOneWidget,
      );
      // Tapping Resume on the toast retries resumeBuild.
      control.resumeError = null;
      await tester.tap(find.text('Resume'));
      await frames(tester);
      expect(control.calls.where((c) => c == 'resume $aid'), hasLength(2));
      await tester.pump(const Duration(seconds: 5));
    });
  });
}
