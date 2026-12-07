import 'package:clax_app/agent/timings.dart';
import 'package:clax_app/clax/fake_api.dart';
import 'package:clax_app/platform/apps/apps_host.dart';
import 'package:clax_app/platform/settings_store.dart';
import 'package:clax_app/ui/app_screen.dart';
import 'package:clax_app/ui/host_protocol.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

import '../support/fake_clock.dart';
import '../support/fake_surface.dart';
import '../support/fake_voice.dart';

class _AutoPrompter implements AppsConsentPrompter {
  @override
  Future<AppsConsentChoice> askList({required String callerTitle}) async =>
      AppsConsentChoice.allowAlways;

  @override
  Future<AppsConsentChoice> askEdit({
    required String callerTitle,
    required String targetTitle,
    required EditConsentAction action,
    required List<String> extraCapabilities,
  }) async => AppsConsentChoice.allowAlways;

  @override
  Future<AppsConsentChoice> askRequest({
    required String callerTitle,
    required String targetTitle,
    required String prompt,
    required List<String> extraCapabilities,
  }) async => AppsConsentChoice.allowOnce;
}

void main() {
  void phone(WidgetTester tester) {
    tester.view.physicalSize = const Size(400, 800);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
  }

  AppsHost makeHost(FakeClaxApi api, AppsGrantStore grants, FakeClock clock) =>
      AppsHost(
        api: api,
        grants: grants,
        isHome: (_) => false,
        isUpdating: (_) => false,
        isChanging: (_) => false,
        hold: <T>(_, run) => run(),
        canRequestAgent: () => true,
        prompt: _AutoPrompter(),
        clock: clock,
      );

  Widget wrap({
    required String aid,
    required FakeClaxApi api,
    required FakeAppSurface surface,
    required FakeClock clock,
    AppsHost? apps,
    bool covered = false,
  }) => MaterialApp(
    home: AppScreen(
      aid: aid,
      base: Uri.parse('http://127.0.0.1:7999/'),
      api: api,
      surface: surface,
      voice: FakeVoice(),
      settings: AppSettings(),
      timings: const NoTimings(),
      worker: const Stream.empty(),
      apps: apps,
      covered: covered,
      clock: clock,
    ),
  );

  testWidgets('routes apps calls to AppsHost, refuses wrong document, and answers unavailable without host', (
    tester,
  ) async {
    phone(tester);
    final api = FakeClaxApi();
    final caller = api.seedArtifact('Editor', {'index.html': '<h1>E</h1>'});
    api.seedArtifact('Timer', {'index.html': '<h1>T</h1>'});
    final clock = FakeClock();
    final grants = AppsGrantStore.memory(clock: clock);
    final host = makeHost(api, grants, clock);
    addTearDown(() {
      host.dispose();
      grants.dispose();
    });

    final surface = FakeAppSurface();
    await tester.pumpWidget(
      wrap(aid: caller, api: api, surface: surface, clock: clock, apps: host),
    );
    await tester.pump();

    surface.push(
      const DeviceRequest(id: 'a1', cap: 'apps', method: 'list', args: []),
    );
    await tester.pump();
    await tester.pump();

    final ok = surface.hostCalls.whereType<DeviceResult>().single;
    expect((ok.id, ok.code), ('a1', null));
    expect((ok.value as List<Object?>), hasLength(2));

    // Spoofed/navigated document is refused before reaching AppsHost.
    surface.document = 'other0000001';
    surface.push(
      const DeviceRequest(id: 'a2', cap: 'apps', method: 'list', args: []),
    );
    await tester.pump();
    await tester.pump();

    final refused = surface.hostCalls.whereType<DeviceResult>().last;
    expect((refused.id, refused.code), ('a2', 'refused'));

    // Without AppsHost, calls answer unavailable.
    final s2 = FakeAppSurface();
    await tester.pumpWidget(
      wrap(aid: caller, api: api, surface: s2, clock: clock, apps: null),
    );
    await tester.pump();
    s2.push(
      const DeviceRequest(id: 'a3', cap: 'edit_apps', method: 'read', args: ['x']),
    );
    await tester.pump();
    await tester.pump();
    final unavail = s2.hostCalls.whereType<DeviceResult>().single;
    expect((unavail.id, unavail.code), ('a3', 'unavailable'));
  });

  testWidgets('forwards AppsDeviceEvent only when mayPushList and buffers across hide/show', (
    tester,
  ) async {
    phone(tester);
    final api = FakeClaxApi();
    final caller = api.seedArtifact('Editor', {'index.html': '<h1>E</h1>'});
    final clock = FakeClock();
    final grants = AppsGrantStore.memory(clock: clock);
    final host = makeHost(api, grants, clock);
    addTearDown(() {
      host.dispose();
      grants.dispose();
    });

    final surface = FakeAppSurface();
    await tester.pumpWidget(
      wrap(aid: caller, api: api, surface: surface, clock: clock, apps: host),
    );
    await tester.pump();

    // Before list grant, notifyAppsChanged pushes nothing.
    await host.notifyAppsChanged();
    await tester.pump();
    expect(surface.hostCalls.whereType<AppsDeviceEvent>(), isEmpty);

    // Grant via apps.list.
    surface.push(
      const DeviceRequest(id: 'l1', cap: 'apps', method: 'list', args: []),
    );
    await tester.pump();
    await tester.pump();

    // While visible, updates push immediately.
    api.seedArtifact('Notes', {'index.html': '<h1>N</h1>'});
    await host.notifyAppsChanged();
    await tester.pump();
    final firstPush = surface.hostCalls.whereType<AppsDeviceEvent>().toList();
    expect(firstPush, hasLength(1));
    expect(firstPush.single.apps, hasLength(2));

    // Cover screen: updates buffer in _appsBehind instead of pushing.
    await tester.pumpWidget(
      wrap(
        aid: caller,
        api: api,
        surface: surface,
        clock: clock,
        apps: host,
        covered: true,
      ),
    );
    await tester.pump();
    api.seedArtifact('Habit', {'index.html': '<h1>H</h1>'});
    await host.notifyAppsChanged();
    await tester.pump();
    expect(surface.hostCalls.whereType<AppsDeviceEvent>(), hasLength(1));

    // Uncover screen: buffered update flushes once.
    await tester.pumpWidget(
      wrap(
        aid: caller,
        api: api,
        surface: surface,
        clock: clock,
        apps: host,
        covered: false,
      ),
    );
    await tester.pump();
    final afterUncover = surface.hostCalls.whereType<AppsDeviceEvent>().toList();
    expect(afterUncover, hasLength(2));
    expect(afterUncover.last.apps, hasLength(3));
  });
}
