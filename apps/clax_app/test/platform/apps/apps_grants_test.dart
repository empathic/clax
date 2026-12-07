import 'dart:io';

import 'package:clax_app/platform/apps/apps_grants.dart';
import 'package:flutter_test/flutter_test.dart';

import '../../support/fake_clock.dart';

void main() {
  test('file-backed store persists list and edit grants across reloads', () async {
    final dir = await Directory.systemTemp.createTemp('apps-grants-test-');
    addTearDown(() => dir.delete(recursive: true));
    final file = File('${dir.path}/apps-grants.json');
    final clock = FakeClock();

    final store = AppsGrantStore.file(file, clock: clock);
    final events = <void>[];
    final sub = store.changes.listen((_) => events.add(null));
    addTearDown(() async {
      await sub.cancel();
      store.dispose();
    });

    await store.setListGrant('caller000001', allowed: true);
    await store.setListGrant('caller000002', allowed: false);
    await store.setEditGrant('caller000001', 'target000001', allowed: true);
    await store.setEditGrant('caller000001', 'target000002', allowed: false);
    await store.setEditGrant('caller000002', 'target000001', allowed: true);

    expect(events, hasLength(5));
    expect(store.listGrant('caller000001')?.allowed, isTrue);
    expect(store.listGrant('caller000002')?.allowed, isFalse);
    expect(store.editGrant('caller000001', 'target000001')?.allowed, isTrue);
    expect(store.editGrant('caller000001', 'target000002')?.allowed, isFalse);
    expect(store.editTargetsOf('caller000001').keys, unorderedEquals([
      'target000001',
      'target000002',
    ]));
    expect(store.editorsOf('target000001').keys, unorderedEquals([
      'caller000001',
      'caller000002',
    ]));

    // Reload from disk and verify exact parity.
    final reloaded = AppsGrantStore.file(file, clock: clock);
    addTearDown(reloaded.dispose);
    expect(reloaded.listGrant('caller000001')?.allowed, isTrue);
    expect(reloaded.listGrant('caller000002')?.allowed, isFalse);
    expect(reloaded.editGrant('caller000001', 'target000001')?.allowed, isTrue);
    expect(reloaded.editGrant('caller000001', 'target000002')?.allowed, isFalse);
    expect(reloaded.editorsOf('target000001').keys, unorderedEquals([
      'caller000001',
      'caller000002',
    ]));
  });

  test('clearListGrant, clearEditGrant, and forget purge both sides', () async {
    final store = AppsGrantStore.memory(clock: FakeClock());
    addTearDown(store.dispose);

    await store.setListGrant('app111111111', allowed: true);
    await store.setEditGrant('app111111111', 'app222222222', allowed: true);
    await store.setEditGrant('app333333333', 'app111111111', allowed: true);
    await store.setEditGrant('app222222222', 'app333333333', allowed: false);

    await store.clearListGrant('app111111111');
    expect(store.listGrant('app111111111'), isNull);

    await store.clearEditGrant('app222222222', 'app333333333');
    expect(store.editGrant('app222222222', 'app333333333'), isNull);

    // Re-add list grant so forget clears list + outgoing + incoming edit grants.
    await store.setListGrant('app111111111', allowed: false);
    await store.forget('app111111111');
    expect(store.listGrant('app111111111'), isNull);
    expect(store.editTargetsOf('app111111111'), isEmpty);
    expect(store.editorsOf('app111111111'), isEmpty);
    expect(store.editGrant('app333333333', 'app111111111'), isNull);
  });

  test('corrupt JSON file starts empty cleanly', () async {
    final dir = await Directory.systemTemp.createTemp('apps-grants-corrupt-');
    addTearDown(() => dir.delete(recursive: true));
    final file = File('${dir.path}/apps-grants.json');
    await file.writeAsString('{not valid json');

    final store = AppsGrantStore.file(file, clock: FakeClock());
    addTearDown(store.dispose);
    expect(store.listGrant('app111111111'), isNull);
    await store.setListGrant('app111111111', allowed: true);
    expect(store.listGrant('app111111111')?.allowed, isTrue);
  });
}
