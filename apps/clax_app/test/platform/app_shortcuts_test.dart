import 'dart:async';

import 'package:clax_app/clax/api.dart';
import 'package:clax_app/clax/fake_api.dart';
import 'package:clax_app/home/home_host.dart';
import 'package:clax_app/home/home_layout.dart';
import 'package:clax_app/home/home_settings.dart';
import 'package:clax_app/platform/app_shortcuts.dart';
import 'package:clax_app/ui/app_icon.dart';
import 'package:clax_app/ui/launcher.dart' show tileHue;
import 'package:clax_app/ui/make_service.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

const _page = {'index.html': '<!doctype html><title>x</title>'};

class _NoopActions implements HomeActions {
  @override
  void open(String id) {}
  @override
  void openMake(String id) {}
  @override
  void newApp() {}
  @override
  Future<String?> menu(String id, Rect anchor, List<HomeMenuItem> items) async =>
      null;
  @override
  void openInbox() {}
  @override
  void openSettings() {}
  @override
  void importApp() {}
  @override
  void getApps() {}
}

ArtifactSummary _summary(
  String id,
  String title, {
  String updatedAt = '2026-01-01T00:00:00Z',
  String? icon,
}) => ArtifactSummary(
  id: id,
  title: title,
  currentVersion: 1,
  updatedAt: updatedAt,
  icon: icon,
);

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  final messenger =
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
  const channel = MethodChannel(ChannelAppShortcuts.channelName);

  group('ChannelAppShortcuts', () {
    late List<MethodCall> calls;
    Object? canPinReply;
    Object? pinReply;
    Object? throwError;

    setUp(() {
      calls = [];
      canPinReply = true;
      pinReply = true;
      throwError = null;
      messenger.setMockMethodCallHandler(channel, (call) async {
        calls.add(call);
        if (throwError case final Object err) throw err;
        return switch (call.method) {
          'canPin' => canPinReply,
          'pin' => pinReply,
          _ => null,
        };
      });
    });

    tearDown(() => messenger.setMockMethodCallHandler(channel, null));

    test('sync, canPin, and pin send expected channel payloads', () async {
      final png = Uint8List.fromList([1, 2, 3, 4]);
      final shortcuts = ChannelAppShortcuts();
      final item = AppShortcutItem(
        id: '7q3k9mzx2b4t',
        title: 'Runs',
        starred: true,
        monogram: 'R',
        emoji: '🏃',
        hue: 120,
        iconPng: png,
      );

      await shortcuts.sync([item]);
      expect(await shortcuts.canPin(), isTrue);
      expect(await shortcuts.pin(item), isTrue);

      expect(calls.map((c) => c.method), ['sync', 'canPin', 'pin']);
      expect(calls[0].arguments, {
        'apps': [item.toMap()],
      });
      expect(calls[2].arguments, item.toMap());
    });

    test('swallows MissingPluginException and PlatformException', () async {
      final shortcuts = ChannelAppShortcuts();
      const item = AppShortcutItem(
        id: '7q3k9mzx2b4t',
        title: 'Runs',
        starred: false,
        monogram: 'R',
        hue: 42,
      );

      messenger.setMockMethodCallHandler(channel, null);
      await shortcuts.sync([item]);
      expect(await shortcuts.canPin(), isFalse);
      expect(await shortcuts.pin(item), isFalse);

      messenger.setMockMethodCallHandler(channel, (_) async {
        throw PlatformException(code: 'boom');
      });
      await shortcuts.sync([item]);
      expect(await shortcuts.canPin(), isFalse);
      expect(await shortcuts.pin(item), isFalse);
    });
  });

  group('selectShortcutApps', () {
    test('puts starred apps first in layout order, then remaining by recency', () {
      final a = _summary('000000000001', 'Alpha', updatedAt: '2026-01-05T00:00:00Z');
      final b = _summary('000000000002', 'Beta', updatedAt: '2026-01-02T00:00:00Z');
      final c = _summary('000000000003', 'Gamma', updatedAt: '2026-01-04T00:00:00Z');
      final d = _summary('000000000004', 'Delta', updatedAt: '2026-01-01T00:00:00Z');

      final ranked = selectShortcutApps(
        summaries: [a, b, c, d],
        starred: ['000000000004', '999999999999', '000000000002'],
        openedAt: {
          '000000000003': DateTime.utc(2026, 1, 10),
        },
      );

      expect(
        ranked.map((r) => (r.app.id, r.starred)).toList(),
        [
          ('000000000004', true),
          ('000000000002', true),
          ('000000000003', false),
          ('000000000001', false),
        ],
      );
    });

    test('respects limit and handles empty summaries', () {
      final a = _summary('000000000001', 'Alpha', updatedAt: '2026-01-05T00:00:00Z');
      final b = _summary('000000000002', 'Beta', updatedAt: '2026-01-04T00:00:00Z');
      final c = _summary('000000000003', 'Gamma', updatedAt: '2026-01-03T00:00:00Z');

      expect(
        selectShortcutApps(summaries: [a, b, c], starred: const [], limit: 2)
            .map((r) => r.app.id),
        ['000000000001', '000000000002'],
      );
      expect(
        selectShortcutApps(summaries: const [], starred: const ['000000000001']),
        isEmpty,
      );
    });
  });

  group('buildShortcutItem', () {
    test('derives emoji, monogram, fallback title, and deterministic hue', () {
      final emojiApp = _summary('000000000001', 'Run Tracker', icon: '🏃');
      final emojiItem = buildShortcutItem(emojiApp, starred: true);
      expect(emojiItem.title, 'Run Tracker');
      expect(emojiItem.starred, isTrue);
      expect(emojiItem.emoji, '🏃');
      expect(emojiItem.monogram, 'RT');
      expect(emojiItem.hue, tileHue('000000000001'));

      final wordApp = _summary('000000000002', 'Daily Budget', icon: 'money');
      final wordItem = buildShortcutItem(wordApp, starred: false);
      expect(wordItem.emoji, isNull);
      expect(wordItem.monogram, 'DB');

      final untitled = _summary('000000000003', '   ');
      final untitledItem = buildShortcutItem(untitled, starred: false);
      expect(untitledItem.title, 'Untitled app');
      expect(untitledItem.monogram, 'UA');
    });
  });

  group('AppShortcutsSync', () {
    late FakeClaxApi api;
    late FakeClaxStream stream;
    late MakeService makes;
    late HomeHost host;
    late FakeAppShortcuts shortcuts;
    late String homeAid;
    var tick = 0;

    String nextStamp() =>
        DateTime.utc(2026, 1, 1, 0, ++tick).toIso8601String();

    setUp(() {
      tick = 0;
      api = FakeClaxApi(clock: nextStamp);
      homeAid = api.seedArtifact('Home', _page);
      stream = api.stream() as FakeClaxStream;
      makes = MakeService.local((r, c, s) => Completer<String>().future);
      shortcuts = FakeAppShortcuts();
    });

    tearDown(() async {
      makes.dispose();
      await stream.close();
    });

    test('skips syncing while summaries are null, then syncs on load and excludes home app', () async {
      final runs = api.seedArtifact('Runs', _page);
      final notes = api.seedArtifact('Notes', _page);
      // Delay listArtifacts until the test checks pre-load state.
      api.failNext('listArtifacts', const ClaxApiError(status: 500, code: 'err', message: 'wait'));
      host = HomeHost(
        api: api,
        stream: stream,
        makes: makes,
        builds: null,
        settings: HomeSettings(homeAppId: homeAid),
        actions: _NoopActions(),
      );
      final sync = AppShortcutsSync(host: host, shortcuts: shortcuts);
      addTearDown(() {
        sync.dispose();
        host.dispose();
      });

      await pumpEventQueue();
      expect(host.summaries, isNull);
      expect(shortcuts.synced, isEmpty, reason: 'must never wipe before initial load');

      await host.load();
      await pumpEventQueue();
      expect(shortcuts.synced, hasLength(1));
      final ids = shortcuts.synced.last.map((i) => i.id).toList();
      expect(ids, containsAll([runs, notes]));
      expect(ids, isNot(contains(homeAid)));
      expect(ids, [notes, runs]);
    });

    test('re-syncs on create, rename, delete, star/unstar, layout doc event, and recordOpen', () async {
      final runs = api.seedArtifact('Runs', _page);
      final notes = api.seedArtifact('Notes', _page);
      api.putDoc(homeAid, layoutPath, {
        'v': 1,
        'starred': <String>[],
        'order': [notes, runs],
        'groups': <String, Object?>{},
        'seen': [notes, runs],
        'opens': <String, Object?>{},
      });

      host = HomeHost(
        api: api,
        stream: stream,
        makes: makes,
        builds: null,
        settings: HomeSettings(homeAppId: homeAid),
        actions: _NoopActions(),
      );
      final sync = AppShortcutsSync(host: host, shortcuts: shortcuts);
      addTearDown(() {
        sync.dispose();
        host.dispose();
      });

      await pumpEventQueue();
      expect(shortcuts.synced.last.map((i) => i.id), [notes, runs]);

      // Star via HomeLayout.
      await host.layout!.star(runs);
      await pumpEventQueue();
      expect(
        shortcuts.synced.last.map((i) => (i.id, i.starred)),
        [(runs, true), (notes, false)],
      );

      // Unstar via home app writing layout/main + docs:<homeAid> doc event.
      api.putDoc(homeAid, layoutPath, {
        'v': 1,
        'starred': [notes],
        'order': [runs],
        'groups': <String, Object?>{},
        'seen': [notes, runs],
        'opens': <String, Object?>{},
      });
      api.emitStream(
        StreamEvent(
          topic: 'docs:$homeAid',
          type: 'doc',
          data: {'artifact_id': homeAid, 'path': layoutPath, 'version': 3},
        ),
      );
      await pumpEventQueue();
      expect(
        shortcuts.synced.last.map((i) => (i.id, i.starred)),
        [(notes, true), (runs, false)],
      );

      // Create & rename via gallery events.
      await api.registerAppSession(installId: 'i', pid: 1);
      final created = await api.createArtifact(
        PublishRequest(title: 'Plants', files: _page),
      );
      final plants = created.artifact.id;
      await pumpEventQueue();
      expect(shortcuts.synced.last.map((i) => i.id), [notes, plants, runs]);

      await api.publish(
        plants,
        PublishRequest(
          title: 'Garden',
          files: _page,
          ifVersion: created.version.n,
        ),
      );
      await pumpEventQueue();
      expect(
        shortcuts.synced.last.firstWhere((i) => i.id == plants).title,
        'Garden',
      );

      // recordOpen promotes an older unstarred app ahead of newer ones.
      sync.recordOpen(runs, DateTime.utc(2026, 2, 1));
      await pumpEventQueue();
      expect(shortcuts.synced.last.map((i) => i.id), [notes, runs, plants]);

      // Delete removes it from synced shortcuts.
      await api.deleteArtifact(plants);
      await pumpEventQueue();
      expect(shortcuts.synced.last.map((i) => i.id), [notes, runs]);
    });

    test('deduplicates unrelated HomeHost notifications', () async {
      api.seedArtifact('Runs', _page);
      host = HomeHost(
        api: api,
        stream: stream,
        makes: makes,
        builds: null,
        settings: HomeSettings(homeAppId: homeAid),
        actions: _NoopActions(),
      );
      final sync = AppShortcutsSync(host: host, shortcuts: shortcuts);
      addTearDown(() {
        sync.dispose();
        host.dispose();
      });

      await pumpEventQueue();
      final countBefore = shortcuts.synced.length;
      expect(countBefore, greaterThanOrEqualTo(1));

      // Unrelated unread, toolbar, and query changes must not trigger sync.
      api.emitStream(
        const StreamEvent(topic: 'inbox', type: 'inbox_item', data: {'unread': 5}),
      );
      final holder = Object();
      host.holdToolbar(holder, true);
      host.setQuery('run');
      host.setQuery('');
      host.holdToolbar(holder, false);
      await pumpEventQueue();

      expect(shortcuts.synced.length, countBefore);
    });

    test('serializes concurrent syncs and coalesces bursts to the latest snapshot', () async {
      final a = api.seedArtifact('Alpha', _page);
      final b = api.seedArtifact('Beta', _page);
      final c = api.seedArtifact('Gamma', _page);
      final gate = Completer<void>();
      var calls = 0;
      shortcuts = FakeAppShortcuts(
        onSync: (_) async {
          calls++;
          if (calls == 1) await gate.future;
        },
      );
      host = HomeHost(
        api: api,
        stream: stream,
        makes: makes,
        builds: null,
        settings: HomeSettings(homeAppId: homeAid),
        actions: _NoopActions(),
      );
      final sync = AppShortcutsSync(host: host, shortcuts: shortcuts);
      addTearDown(() {
        sync.dispose();
        host.dispose();
      });

      await pumpEventQueue();
      expect(shortcuts.synced, hasLength(1), reason: 'first sync is in flight');

      // Burst two open-recency updates while the first sync is held.
      sync.recordOpen(a, DateTime.utc(2026, 2, 1));
      sync.recordOpen(b, DateTime.utc(2026, 2, 2));
      await pumpEventQueue();
      expect(shortcuts.synced, hasLength(1), reason: 'must not overlap in-flight sync');

      gate.complete();
      await pumpEventQueue();
      expect(shortcuts.synced, hasLength(2), reason: 'coalesced into one follow-up sync');
      expect(shortcuts.synced.last.map((i) => i.id), [b, a, c]);
    });

    test('rasterizes SVGs only for top iconSlots and caches by (id, svg)', () async {
      const svg =
          '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><rect width="64" height="64" fill="#f80"/></svg>';
      final a = api.seedArtifact('One', {..._page, 'icon.svg': svg});
      final b = api.seedArtifact('Two', {..._page, 'icon.svg': svg});
      final c = api.seedArtifact('Three', {..._page, 'icon.svg': svg});
      final icons = AppIcons(api, clean: cleanIconsHere);
      var rendered = 0;

      host = HomeHost(
        api: api,
        stream: stream,
        makes: makes,
        builds: null,
        icons: icons,
        settings: HomeSettings(homeAppId: homeAid),
        actions: _NoopActions(),
      );
      final sync = AppShortcutsSync(
        host: host,
        shortcuts: shortcuts,
        includeIcons: true,
        iconSlots: 2,
        renderSvgPng: (s) async {
          rendered++;
          return Uint8List.fromList([rendered]);
        },
      );
      addTearDown(() {
        sync.dispose();
        host.dispose();
        icons.dispose();
      });

      await pumpEventQueue();
      final last = shortcuts.synced.last;
      expect(last.map((i) => i.id), [c, b, a]);
      expect(last[0].iconPng, isNotNull);
      expect(last[1].iconPng, isNotNull);
      expect(last[2].iconPng, isNull, reason: 'beyond iconSlots');
      expect(rendered, 2);

      // Re-syncing without SVG change reuses the cache.
      sync.syncNow();
      await pumpEventQueue();
      expect(rendered, 2);
    });
  });
}
