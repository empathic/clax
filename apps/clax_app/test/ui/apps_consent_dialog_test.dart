import 'package:clax_app/platform/apps/apps_host.dart';
import 'package:clax_app/ui/apps_consent_dialog.dart';
import 'package:clax_app/ui/kit/kit.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

import '../support/fake_clock.dart';

void main() {
  Future<BuildContext> pumpHost(WidgetTester tester) async {
    late BuildContext ctx;
    await tester.pumpWidget(
      MaterialApp(
        home: Builder(
          builder: (context) {
            ctx = context;
            return const Scaffold(body: Text('host'));
          },
        ),
      ),
    );
    return ctx;
  }

  testWidgets('showAppsListConsent enforces 500 ms arming and focuses Don’t allow', (
    tester,
  ) async {
    final clock = FakeClock();
    final ctx = await pumpHost(tester);
    final result = showAppsListConsent(
      ctx,
      callerTitle: 'Launcher',
      clock: clock,
    );
    await tester.pump();
    await tester.pump();

    expect(find.text('Let “Launcher” see your list of apps?'), findsOneWidget);
    expect(find.text('Allow in a moment…'), findsOneWidget);

    // Tapping Allow before arming completes does nothing.
    await tester.tap(find.text('Allow'));
    await tester.pump();
    expect(find.text('Let “Launcher” see your list of apps?'), findsOneWidget);

    // Advancing clock by 500 ms arms the primary button.
    await clock.advance(appsConsentArmDelay);
    await tester.pump();
    await tester.tap(find.text('Allow'));
    await tester.pumpAndSettle();

    expect(await result, AppsConsentChoice.allowAlways);
  });

  testWidgets('showAppsListConsent Don’t allow returns deny; barrier tap returns dismissed', (
    tester,
  ) async {
    final clock = FakeClock();
    final ctx = await pumpHost(tester);

    final denied = showAppsListConsent(
      ctx,
      callerTitle: 'Launcher',
      clock: clock,
    );
    await tester.pump();
    await tester.pump();
    await tester.tap(find.text('Don’t allow'));
    await tester.pumpAndSettle();
    expect(await denied, AppsConsentChoice.deny);

    final dismissed = showAppsListConsent(
      ctx,
      callerTitle: 'Launcher',
      clock: clock,
    );
    await tester.pump();
    await tester.pump();
    await tester.tapAt(const Offset(5, 5));
    await tester.pumpAndSettle();
    expect(await dismissed, AppsConsentChoice.dismissed);
  });

  testWidgets('showEditAppConsent defaults Always unchecked and shows publish paths and privilege warning', (
    tester,
  ) async {
    final clock = FakeClock();
    final ctx = await pumpHost(tester);

    final res = showEditAppConsent(
      ctx,
      callerTitle: 'Theme Studio',
      targetTitle: 'Timer',
      publishPaths: const [
        'a.css',
        'b.css',
        'c.css',
        'd.css',
        'e.css',
        'f.css',
        'g.css',
        'h.css',
      ],
      extraCapabilities: const ['net', 'camera'],
      clock: clock,
    );
    await tester.pump();
    await tester.pump();

    expect(find.text('Let “Theme Studio” edit “Timer”?'), findsOneWidget);
    expect(
      find.text('You can restore earlier versions in Versions.'),
      findsOneWidget,
    );
    expect(find.byKey(const ValueKey('apps-consent-paths')), findsOneWidget);
    expect(find.text('a.css'), findsOneWidget);
    expect(find.text('+2 more'), findsOneWidget);
    expect(find.byKey(const ValueKey('apps-consent-warning')), findsOneWidget);
    expect(
      find.textContaining('use the internet, use the camera'),
      findsOneWidget,
    );
    // Always allow checkbox is unchecked by default -> Allow once shown.
    expect(find.byType(ClaxCheckbox), findsOneWidget);
    expect(find.text('Allow once'), findsOneWidget);

    await tester.tap(find.text('Always allow for “Timer”'));
    await tester.pump();
    expect(find.text('Always allow'), findsOneWidget);

    await clock.advance(appsConsentArmDelay);
    await tester.pump();
    await tester.tap(find.text('Always allow'));
    await tester.pumpAndSettle();
    expect(await res, AppsConsentChoice.allowAlways);
  });

  testWidgets('showEditRequestConsent shows scrollable verbatim prompt with no Always checkbox and 500 ms arming', (
    tester,
  ) async {
    final clock = FakeClock();
    final ctx = await pumpHost(tester);
    const prompt = 'Add a compact dark-mode switch to the header.\nKeep existing shortcuts.';

    final res = showEditRequestConsent(
      ctx,
      callerTitle: 'Theme Studio',
      targetTitle: 'Timer',
      prompt: prompt,
      extraCapabilities: const ['sample'],
      clock: clock,
    );
    await tester.pump();
    await tester.pump();

    expect(
      find.text('“Theme Studio” wants Clax to change “Timer”'),
      findsOneWidget,
    );
    expect(find.byKey(const ValueKey('apps-consent-prompt')), findsOneWidget);
    expect(find.text(prompt), findsOneWidget);
    expect(find.byType(ClaxCheckbox), findsNothing);
    expect(find.text('Send in a moment…'), findsOneWidget);
    expect(find.textContaining('use Claude'), findsOneWidget);

    // Tap before arming does nothing.
    await tester.tap(find.text('Send to Clax'));
    await tester.pump();
    expect(find.text('Send to Clax'), findsOneWidget);

    await clock.advance(appsConsentArmDelay);
    await tester.pump();
    await tester.tap(find.text('Send to Clax'));
    await tester.pumpAndSettle();
    expect(await res, AppsConsentChoice.allowOnce);
  });
}
