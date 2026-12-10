/// Native consent dialogs for the `apps` and `edit_apps` capabilities.
///
/// Every dialog uses a 500 ms [ClaxArming] delay on its allow/send button and
/// focuses `"Don’t allow"` / `"Cancel"` by default (`focusIndex: 0`) to defend
/// against tap-timing clickjacking. Dismissing without choosing a button
/// returns [AppsConsentChoice.dismissed] and stores nothing.
library;

import 'package:flutter/material.dart';

import '../platform/apps/apps_host.dart';
import '../platform/clock.dart';
import 'kit/kit.dart';
import 'theme.dart';
import 'tokens.g.dart';

/// How long allow/send actions stay unarmed after the dialog first appears.
const appsConsentArmDelay = Duration(milliseconds: 500);

/// Maximum file paths shown explicitly in a publish consent dialog before
/// summarizing the remainder as `+N more`.
const _maxShownPaths = 6;

/// Short phrase describing what a gated capability lets a target app do, used
/// in privilege-mismatch warnings.
String appsCapabilityWarningWord(String cap) => switch (cap) {
  'net' => 'use the internet',
  'sample' => 'use Claude',
  'account' => 'use your account',
  'shell' => 'point at Clax’s controls',
  'notify' => 'send notifications',
  'share' => 'share files and text',
  'file' => 'open and save files',
  'camera' => 'use the camera',
  'location' => 'see your location',
  'apps' => 'see your list of apps',
  'edit_apps' => 'edit your other apps',
  _ => 'use “$cap”',
};

String _quotedOr(String title, String fallback) {
  final trimmed = title.trim();
  return trimmed.isEmpty ? fallback : '“$trimmed”';
}

/// Prompts the owner to allow or deny [callerTitle] seeing their list of apps.
Future<AppsConsentChoice> showAppsListConsent(
  BuildContext context, {
  required String callerTitle,
  Clock clock = const SystemClock(),
}) async {
  final who = _quotedOr(callerTitle, 'this app');
  final got = await ClaxDialog.ask(
    context,
    title: 'Let $who see your list of apps?',
    body:
        'It can see the titles, icons and update times of your apps, not '
        'their data.',
    actions: const [
      ClaxDialogAction('Don’t allow'),
      ClaxDialogAction('Allow', kind: ClaxButtonKind.primary),
    ],
    defaultIndex: 1,
    focusIndex: 0,
    arming: ClaxArming(
      delay: appsConsentArmDelay,
      waiting: 'Allow in a moment…',
      clock: clock,
    ),
  );
  return switch (got.index) {
    0 => AppsConsentChoice.deny,
    1 => AppsConsentChoice.allowAlways,
    _ => AppsConsentChoice.dismissed,
  };
}

/// Prompts the owner for per-pair `(caller, target)` consent to read or
/// publish a new version of [targetTitle].
///
/// When [publishPaths] is non-null, lists the affected file paths and reminds
/// the owner that earlier versions can be restored in Versions. When
/// [extraCapabilities] is non-empty, displays a privilege-mismatch warning
/// naming the gated capabilities [targetTitle] declares beyond the caller.
Future<AppsConsentChoice> showEditAppConsent(
  BuildContext context, {
  required String callerTitle,
  required String targetTitle,
  required List<String>? publishPaths,
  required List<String> extraCapabilities,
  Clock clock = const SystemClock(),
}) async {
  final caller = _quotedOr(callerTitle, 'this app');
  final target = _quotedOr(targetTitle, 'this app');
  final isPublish = publishPaths != null;
  final title = isPublish
      ? 'Let $caller edit $target?'
      : 'Let $caller read the files of $target?';
  final body = isPublish
      ? 'You can restore earlier versions in Versions.'
      : 'It can read the text files of $target, not its permissions or '
            'settings.';
  final hasPaths = publishPaths != null && publishPaths.isNotEmpty;
  final hasWarning = extraCapabilities.isNotEmpty;
  final got = await ClaxDialog.ask(
    context,
    title: title,
    body: body,
    content: (hasPaths || hasWarning)
        ? Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              if (hasPaths) _PathsBox(paths: publishPaths),
              if (hasPaths && hasWarning) const SizedBox(height: ClaxSpace.s8),
              if (hasWarning)
                _PrivilegeWarning(
                  target: target,
                  extraCapabilities: extraCapabilities,
                ),
            ],
          )
        : null,
    suppression: 'Always allow for $target',
    actions: const [
      ClaxDialogAction('Don’t allow'),
      ClaxDialogAction(
        'Allow once',
        kind: ClaxButtonKind.primary,
        suppressedLabel: 'Always allow',
      ),
    ],
    defaultIndex: 1,
    focusIndex: 0,
    arming: ClaxArming(
      delay: appsConsentArmDelay,
      waiting: 'Allow in a moment…',
      clock: clock,
    ),
  );
  return switch (got.index) {
    0 => AppsConsentChoice.deny,
    1 => got.suppressed
        ? AppsConsentChoice.allowAlways
        : AppsConsentChoice.allowOnce,
    _ => AppsConsentChoice.dismissed,
  };
}

/// Mandatory per-request confirmation dialog for `edit_apps.request`, showing
/// [callerTitle], [targetTitle], and the full verbatim [prompt] in a
/// scrollable box. Never offers a standing "Always allow" toggle.
Future<AppsConsentChoice> showEditRequestConsent(
  BuildContext context, {
  required String callerTitle,
  required String targetTitle,
  required String prompt,
  required List<String> extraCapabilities,
  Clock clock = const SystemClock(),
}) async {
  final caller = _quotedOr(callerTitle, 'This app');
  final target = _quotedOr(targetTitle, 'this app');
  final got = await ClaxDialog.ask(
    context,
    title: '$caller wants Clax to change $target',
    body: 'Clax will work on $target with this request:',
    content: Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        _PromptBox(prompt: prompt),
        if (extraCapabilities.isNotEmpty) ...[
          const SizedBox(height: ClaxSpace.s8),
          _PrivilegeWarning(
            target: target,
            extraCapabilities: extraCapabilities,
          ),
        ],
      ],
    ),
    actions: const [
      ClaxDialogAction('Cancel'),
      ClaxDialogAction('Send to Clax', kind: ClaxButtonKind.primary),
    ],
    defaultIndex: 1,
    focusIndex: 0,
    arming: ClaxArming(
      delay: appsConsentArmDelay,
      waiting: 'Send in a moment…',
      clock: clock,
    ),
  );
  return switch (got.index) {
    0 => AppsConsentChoice.deny,
    1 => AppsConsentChoice.allowOnce,
    _ => AppsConsentChoice.dismissed,
  };
}

/// [AppsConsentPrompter] backed by the native [ClaxDialog] helpers above.
class DialogAppsConsentPrompter implements AppsConsentPrompter {
  DialogAppsConsentPrompter({
    required this.navigator,
    this.clock = const SystemClock(),
  });

  final NavigatorState? Function() navigator;
  final Clock clock;

  @override
  Future<AppsConsentChoice> askList({required String callerTitle}) async {
    final nav = navigator();
    if (nav == null || !nav.mounted) return AppsConsentChoice.dismissed;
    return showAppsListConsent(
      nav.context,
      callerTitle: callerTitle,
      clock: clock,
    );
  }

  @override
  Future<AppsConsentChoice> askEdit({
    required String callerTitle,
    required String targetTitle,
    required EditConsentAction action,
    required List<String> extraCapabilities,
  }) async {
    final nav = navigator();
    if (nav == null || !nav.mounted) return AppsConsentChoice.dismissed;
    final paths = switch (action) {
      EditReadAction() => null,
      EditPublishAction(:final paths) => paths,
    };
    return showEditAppConsent(
      nav.context,
      callerTitle: callerTitle,
      targetTitle: targetTitle,
      publishPaths: paths,
      extraCapabilities: extraCapabilities,
      clock: clock,
    );
  }

  @override
  Future<AppsConsentChoice> askRequest({
    required String callerTitle,
    required String targetTitle,
    required String prompt,
    required List<String> extraCapabilities,
  }) async {
    final nav = navigator();
    if (nav == null || !nav.mounted) return AppsConsentChoice.dismissed;
    return showEditRequestConsent(
      nav.context,
      callerTitle: callerTitle,
      targetTitle: targetTitle,
      prompt: prompt,
      extraCapabilities: extraCapabilities,
      clock: clock,
    );
  }
}

class _PathsBox extends StatelessWidget {
  const _PathsBox({required this.paths});
  final List<String> paths;

  @override
  Widget build(BuildContext context) {
    final p = claxPalette(context);
    final theme = Theme.of(context);
    final shown = paths.take(_maxShownPaths).toList();
    final extra = paths.length - shown.length;
    return DecoratedBox(
      key: const ValueKey('apps-consent-paths'),
      decoration: BoxDecoration(
        color: p.bg,
        borderRadius: BorderRadius.circular(ClaxRadius.sm),
        border: Border.all(color: p.border),
      ),
      child: Padding(
        padding: const EdgeInsets.all(ClaxSpace.s8),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(
              'Files changed:',
              style: theme.textTheme.labelSmall?.copyWith(color: p.muted),
            ),
            const SizedBox(height: ClaxSpace.s4),
            for (final path in shown)
              Text(
                path,
                style: theme.textTheme.bodySmall?.copyWith(
                  fontFamily: 'monospace',
                ),
              ),
            if (extra > 0)
              Text(
                '+$extra more',
                style: theme.textTheme.bodySmall?.copyWith(color: p.muted),
              ),
          ],
        ),
      ),
    );
  }
}

class _PromptBox extends StatelessWidget {
  const _PromptBox({required this.prompt});
  final String prompt;

  @override
  Widget build(BuildContext context) {
    final p = claxPalette(context);
    final theme = Theme.of(context);
    return DecoratedBox(
      key: const ValueKey('apps-consent-prompt-box'),
      decoration: BoxDecoration(
        color: p.bg,
        borderRadius: BorderRadius.circular(ClaxRadius.sm),
        border: Border.all(color: p.border),
      ),
      child: ConstrainedBox(
        constraints: const BoxConstraints(maxHeight: 200),
        child: SingleChildScrollView(
          padding: const EdgeInsets.all(ClaxSpace.s12),
          child: SelectableText(
            prompt,
            key: const ValueKey('apps-consent-prompt'),
            style: theme.textTheme.bodyMedium,
          ),
        ),
      ),
    );
  }
}

class _PrivilegeWarning extends StatelessWidget {
  const _PrivilegeWarning({
    required this.target,
    required this.extraCapabilities,
  });

  final String target;
  final List<String> extraCapabilities;

  @override
  Widget build(BuildContext context) {
    final p = claxPalette(context);
    final theme = Theme.of(context);
    final words = extraCapabilities.map(appsCapabilityWarningWord).join(', ');
    return DecoratedBox(
      key: const ValueKey('apps-consent-warning'),
      decoration: BoxDecoration(
        color: p.commentHl,
        borderRadius: BorderRadius.circular(ClaxRadius.sm),
        border: Border.all(color: p.you.withValues(alpha: 0.45)),
      ),
      child: Padding(
        padding: const EdgeInsets.all(ClaxSpace.s8),
        child: Text(
          '$target can $words. Editing it can act through those permissions.',
          style: theme.textTheme.bodySmall?.copyWith(color: p.fg),
        ),
      ),
    );
  }
}
