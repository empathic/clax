import 'dart:async';

import 'package:clax_app/clax/fake_api.dart';
import 'package:clax_app/home/home_host.dart';
import 'package:clax_app/home/home_settings.dart';
import 'package:clax_app/platform/app_shortcuts.dart';
import 'package:clax_app/ui/launcher.dart';
import 'package:clax_app/ui/make_service.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

import '../support/fake_voice.dart';

const _page = {'index.html': '<!doctype html><title>x</title>'};

void main() {
  late FakeClaxApi api;
  late HomeHost host;
  late HomeFlows flows;
  late String app;
  late List<String> opened;
  final nav = GlobalKey<NavigatorState>();

  Future<void> pump(
    WidgetTester tester, {
    FakeAppShortcuts? shortcuts,
  }) async {
    api = FakeClaxApi();
    opened = [];
    final home = api.seedArtifact('Home', _page);
    app = api.seedArtifact('Runs', _page);
    flows = HomeFlows(
      contextOf: () => nav.currentContext,
      api: api,
      openApp: opened.add,
      voice: FakeVoice.unsupported('No speech here'),
      shortcuts: shortcuts,
    );
    host = HomeHost(
      api: api,
      stream: api.stream(),
      closeStream: true,
      makes: MakeService.local((r, c, s) => Completer<String>().future),
      builds: null,
      settings: HomeSettings(homeAppId: home),
      actions: flows,
    );
    flows.host = host;
    addTearDown(host.dispose);
    await tester.pumpWidget(
      MaterialApp(navigatorKey: nav, home: const Scaffold()),
    );
    await tester.runAsync(host.load);
    await tester.pump();
  }

  testWidgets(
    "the page's items come first, above a divider, and a pick resolves its ID",
    (tester) async {
      await pump(tester);
      final picked = flows.menu(app, Rect.zero, const [
        (id: 'star', label: 'Star'),
        (id: 'rm', label: 'Remove from group'),
      ]);
      await tester.pumpAndSettle();
      final star = tester.getTopLeft(find.text('Star'));
      final remove = tester.getTopLeft(find.text('Remove from group'));
      final open = tester.getTopLeft(find.text('Open'));
      expect(star.dy, lessThan(remove.dy));
      expect(remove.dy, lessThan(open.dy));
      expect(find.byType(Divider), findsOneWidget);
      await tester.tap(find.byKey(const ValueKey('home-item-star')));
      await tester.pumpAndSettle();
      expect(await picked, 'star');
      expect(opened, isEmpty);
    },
  );

  testWidgets(
    "Clax's own item acts and resolves null; a dismissal resolves null",
    (tester) async {
      await pump(tester);
      var picked = flows.menu(app, Rect.zero, const [
        (id: 'star', label: 'Star'),
      ]);
      await tester.pumpAndSettle();
      await tester.tap(find.text('Open'));
      await tester.pumpAndSettle();
      expect(await picked, isNull);
      expect(opened, [app]);
      picked = flows.menu(app, Rect.zero, const []);
      await tester.pumpAndSettle();
      expect(find.text('Open'), findsOneWidget);
      expect(find.byType(Divider), findsNothing);
      await tester.tapAt(const Offset(10, 10));
      await tester.pumpAndSettle();
      expect(find.text('Open'), findsNothing);
      expect(await picked, isNull);
    },
  );

  testWidgets('the menu opens anchored at the rect the page gives, with no '
      'bottom sheet', (tester) async {
    await pump(tester);
    const at = Rect.fromLTWH(120, 300, 80, 96);
    final picked = flows.menu(app, at, const [(id: 'star', label: 'Star')]);
    await tester.pumpAndSettle();
    expect(find.byType(BottomSheet), findsNothing);
    final star = tester.getRect(
      find.ancestor(of: find.text('Star'), matching: find.byType(MenuItemButton)),
    );
    expect(star.top - at.bottom, inInclusiveRange(-8.0, 8.0));
    expect((star.left - at.left).abs(), lessThanOrEqualTo(8.0));
    await tester.tapAt(const Offset(10, 10));
    await tester.pumpAndSettle();
    expect(await picked, isNull);
  });

  testWidgets('a menu for an app not listed resolves null and shows nothing', (
    tester,
  ) async {
    await pump(tester);
    final picked = flows.menu('nope', Rect.zero, const [
      (id: 'star', label: 'Star'),
    ]);
    await tester.pumpAndSettle();
    expect(find.text('Star'), findsNothing);
    expect(await picked, isNull);
  });

  testWidgets('offers Add to Home screen when pinning is supported and pins the app', (
    tester,
  ) async {
    final shortcuts = FakeAppShortcuts(pinSupported: true, pinResult: true);
    await pump(tester, shortcuts: shortcuts);
    final picked = flows.menu(app, Rect.zero, const []);
    await tester.pumpAndSettle();
    expect(find.text('Add to Home screen'), findsOneWidget);
    await tester.tap(find.text('Add to Home screen'));
    await tester.pumpAndSettle();
    expect(await picked, isNull);
    expect(shortcuts.pinned, hasLength(1));
    expect(shortcuts.pinned.single.id, app);
    expect(shortcuts.pinned.single.title, 'Runs');
    expect(find.byType(SnackBar), findsNothing);
  });

  testWidgets('shows a toast when pinning is refused', (tester) async {
    final shortcuts = FakeAppShortcuts(pinSupported: true, pinResult: false);
    await pump(tester, shortcuts: shortcuts);
    final picked = flows.menu(app, Rect.zero, const []);
    await tester.pumpAndSettle();
    await tester.tap(find.text('Add to Home screen'));
    await tester.pumpAndSettle();
    expect(await picked, isNull);
    expect(shortcuts.pinned, hasLength(1));
    expect(find.text('Couldn’t add shortcut'), findsOneWidget);
  });

  testWidgets('omits Add to Home screen when pinning is not supported', (
    tester,
  ) async {
    final shortcuts = FakeAppShortcuts(pinSupported: false);
    await pump(tester, shortcuts: shortcuts);
    final picked = flows.menu(app, Rect.zero, const []);
    await tester.pumpAndSettle();
    expect(find.text('Add to Home screen'), findsNothing);
    await tester.tapAt(const Offset(10, 10));
    await tester.pumpAndSettle();
    expect(await picked, isNull);
  });
}
