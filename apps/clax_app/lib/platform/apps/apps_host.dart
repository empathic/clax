/// ClaxApp host for the `apps` (list apps) and `edit_apps` (read, publish,
/// request changes on another app) capabilities.
///
/// Enforces hard target invariants (valid 12-char ID, no self-target, no home
/// app, no drafts, no live pages), serialized runtime consent dialogs,
/// privilege-mismatch detection, capability non-escalation (`clax.json`
/// forbidden; capabilities passed as null/unchanged), `index.html`
/// carry-forward on partial publishes, and concurrency serialization via
/// [hold].
library;

import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import '../../agent/edit_result.dart' show pathProblem;
import '../../agent/icon_svg.dart' show appIconPath, iconProblem;
import '../../clax/api.dart';
import '../../ui/host_protocol.dart' show DeviceRequest, DeviceResult;
import '../clock.dart';
import 'apps_grants.dart';

export 'apps_grants.dart';

/// The gated capabilities matching `crates/clax-core/src/capabilities.rs::GATED`,
/// used to detect privilege mismatches when a caller wants to edit a target
/// with wider permissions.
const gatedCapabilities = <String>[
  'net',
  'sample',
  'account',
  'shell',
  'notify',
  'share',
  'file',
  'camera',
  'location',
  'apps',
  'edit_apps',
];

/// Resolves an app's icon object (`{url}`, `{emoji}`, `{word}`, or
/// `{monogram, hue}`) for `apps.list()` and `edit_apps.read()`.
typedef AppIconResolver = Map<String, Object?> Function(ArtifactSummary app);

/// The owner's answer to an `apps` / `edit_apps` consent dialog.
enum AppsConsentChoice { allowOnce, allowAlways, deny, dismissed }

/// Which action triggered an `edit_apps` consent dialog.
sealed class EditConsentAction {
  const EditConsentAction();
}

final class EditReadAction extends EditConsentAction {
  const EditReadAction();
}

final class EditPublishAction extends EditConsentAction {
  const EditPublishAction(this.paths);
  final List<String> paths;
}

/// UI dialog callbacks injected by the app shell (`apps_consent_dialog.dart`).
abstract interface class AppsConsentPrompter {
  Future<AppsConsentChoice> askList({required String callerTitle});

  Future<AppsConsentChoice> askEdit({
    required String callerTitle,
    required String targetTitle,
    required EditConsentAction action,
    required List<String> extraCapabilities,
  });

  Future<AppsConsentChoice> askRequest({
    required String callerTitle,
    required String targetTitle,
    required String prompt,
    required List<String> extraCapabilities,
  });
}

/// Default fallback icon resolver (used in pure unit tests when no `AppIcons`
/// / `tileFace` resolver is wired).
Map<String, Object?> defaultAppIcon(ArtifactSummary app) {
  final icon = app.icon?.trim();
  if (icon != null && icon.isNotEmpty) {
    final ascii = icon.codeUnits.every((c) => c < 0x80);
    return ascii ? {'word': icon.toLowerCase()} : {'emoji': icon};
  }
  final words = app.title
      .trim()
      .split(RegExp(r'\s+'))
      .where((w) => w.isNotEmpty)
      .toList();
  final letters = words.isEmpty
      ? '?'
      : words.length == 1
      ? words.first.substring(0, 1).toUpperCase()
      : '${words[0].substring(0, 1)}${words[1].substring(0, 1)}'.toUpperCase();
  var h = 0;
  for (final u in app.id.codeUnits) {
    h = (h * 31 + u) % 360;
  }
  return {'monogram': letters, 'hue': h};
}

/// Computes the gated capability names that [targetCaps] declares beyond
/// [callerCaps], in [gatedCapabilities] order. For `net`, also flags when the
/// target declares any host the caller does not declare.
List<String> extraTargetCapabilities(
  Map<String, Object?> callerCaps,
  Map<String, Object?> targetCaps,
) {
  final extra = <String>[];
  for (final cap in gatedCapabilities) {
    if (!targetCaps.containsKey(cap)) continue;
    if (!callerCaps.containsKey(cap)) {
      extra.add(cap);
      continue;
    }
    if (cap == 'net') {
      final callerHosts = _netHosts(callerCaps['net']);
      final targetHosts = _netHosts(targetCaps['net']);
      if (targetHosts.any((h) => !callerHosts.contains(h))) {
        extra.add(cap);
      }
    }
  }
  return extra;
}

Set<String> _netHosts(Object? raw) => switch (raw) {
  {'hosts': final List<Object?> hosts} => {
    for (final h in hosts)
      if (h is String) h,
  },
  _ => const {},
};

/// Handles `apps` and `edit_apps` device requests from ordinary app screens.
class AppsHost {
  AppsHost({
    required this.api,
    required this.grants,
    required this.isHome,
    required this.isUpdating,
    required this.isChanging,
    required this.hold,
    required this.canRequestAgent,
    required this.prompt,
    AppIconResolver? resolveIcon,
    this.onThreadSent,
    Clock? clock,
  }) : resolveIcon = resolveIcon ?? defaultAppIcon,
       clock = clock ?? const SystemClock();

  final ClaxApi api;
  final AppsGrantStore grants;
  final AppIconResolver resolveIcon;
  final bool Function(String aid) isHome;
  final bool Function(String aid) isUpdating;
  final bool Function(String aid) isChanging;
  final Future<T> Function<T>(String aid, Future<T> Function() run) hold;
  final bool Function() canRequestAgent;
  final AppsConsentPrompter prompt;
  final void Function(String targetAid, String threadId)? onThreadSent;
  final Clock clock;

  static final _artifactIdRe = RegExp(r'^[0-9a-hj-km-np-tv-z]{12}$');

  static const maxPatchFiles = 64;
  static const maxFileBytes = 2 * 1024 * 1024;
  static const maxTotalBytes = 8 * 1024 * 1024;
  static const maxTitleChars = 200;
  static const maxDescriptionChars = 500;
  static const maxIconMetaChars = 64;
  static const maxLabelChars = 60;
  static const maxNoteChars = 280;
  static const maxPromptChars = 4000;

  /// Serializes consent dialogs so concurrent calls never stack prompts.
  Future<void> _serialTail = Future<void>.value();

  Future<T> _serialized<T>(Future<T> Function() run) {
    final prev = _serialTail;
    final done = Completer<void>();
    _serialTail = done.future;
    return () async {
      await prev;
      try {
        return await run();
      } finally {
        done.complete();
      }
    }();
  }

  final _listSubscribers = <String>{};
  final _events = StreamController<List<Map<String, Object?>>>.broadcast();

  /// Emits the sanitized app list snapshot (with `self: false`; personalize
  /// per caller via [forCaller]) whenever apps or icons change and at least
  /// one allowed caller is subscribed.
  Stream<List<Map<String, Object?>>> get listEvents => _events.stream;

  /// Whether live `apps` change events may be pushed to [callerAid]: only
  /// while [callerAid] holds an active allow grant and has made a granted
  /// `apps.list()` call.
  bool mayPushList(String callerAid) =>
      grants.listGrant(callerAid)?.allowed == true &&
      _listSubscribers.contains(callerAid);

  /// Personalizes a broadcast [snapshot] for [callerAid] by setting `self`.
  List<Map<String, Object?>> forCaller(
    String callerAid,
    List<Map<String, Object?>> snapshot,
  ) => [
    for (final item in snapshot) {...item, 'self': item['id'] == callerAid},
  ];

  /// Recomputes the sanitized app list and broadcasts it to active
  /// subscribers. No-op when no allowed subscriber is active.
  Future<void> notifyAppsChanged() async {
    if (_events.isClosed) return;
    if (!_listSubscribers.any((aid) => grants.listGrant(aid)?.allowed == true)) {
      return;
    }
    try {
      final list = await _sanitizedList(callerAid: null);
      if (!_events.isClosed) _events.add(list);
    } on Object {
      // Transient fetch failure: subscribers will receive the next update.
    }
  }

  /// Cleans up subscriber state and all grants referencing [aid].
  Future<void> forget(String aid) async {
    _listSubscribers.remove(aid);
    await grants.forget(aid);
  }

  void dispose() {
    _listSubscribers.clear();
    if (!_events.isClosed) unawaited(_events.close());
  }

  /// Dispatches an `apps` or `edit_apps` [DeviceRequest] from [callerAid].
  Future<DeviceResult> handle(String callerAid, DeviceRequest r) async {
    try {
      if (r.cap == 'apps' && r.method == 'list') {
        if (r.args.isNotEmpty) {
          return DeviceResult.error(
            r.id,
            'bad_request',
            'apps.list takes no arguments.',
          );
        }
        return await _list(callerAid, r.id);
      }
      if (r.cap == 'edit_apps') {
        switch (r.method) {
          case 'read':
            return await _read(callerAid, r.id, r.args);
          case 'publish':
            return await _publish(callerAid, r.id, r.args);
          case 'request':
            return await _request(callerAid, r.id, r.args);
        }
      }
      return DeviceResult.error(
        r.id,
        'bad_request',
        'Unknown method ${r.cap}.${r.method}.',
      );
    } on _AppsError catch (e) {
      return DeviceResult.error(r.id, e.code, e.message, extra: e.extra);
    } on ClaxApiError catch (e) {
      if (e.isNotFound) {
        return DeviceResult.error(r.id, 'not_found', 'App not found.');
      }
      if (e.isConflict) {
        final cur = e.current;
        return DeviceResult.error(
          r.id,
          'conflict',
          cur == null
              ? 'Version conflict.'
              : 'App is now at version $cur.',
          extra: cur == null ? null : {'current': cur},
        );
      }
      return DeviceResult.error(r.id, 'unavailable', e.message);
    }
  }

  // --- apps.list ---

  Future<DeviceResult> _list(String callerAid, String reqId) async {
    final granted = await _serialized(() async {
      final existing = grants.listGrant(callerAid);
      if (existing != null) {
        if (!existing.allowed) {
          throw const _AppsError('denied', 'Permission to list apps was denied.');
        }
        return true;
      }
      final callerTitle = await _titleOf(callerAid);
      final choice = await prompt.askList(callerTitle: callerTitle);
      switch (choice) {
        case AppsConsentChoice.allowOnce:
        case AppsConsentChoice.allowAlways:
          await grants.setListGrant(callerAid, allowed: true);
          return true;
        case AppsConsentChoice.deny:
          await grants.setListGrant(callerAid, allowed: false);
          throw const _AppsError('denied', 'Permission to list apps was denied.');
        case AppsConsentChoice.dismissed:
          throw const _AppsError(
            'dismissed',
            'Permission dialog was dismissed.',
          );
      }
    });
    if (!granted) {
      throw const _AppsError('denied', 'Permission to list apps was denied.');
    }
    final list = await _sanitizedList(callerAid: callerAid);
    _listSubscribers.add(callerAid);
    return DeviceResult.ok(reqId, list);
  }

  Future<List<Map<String, Object?>>> _sanitizedList({
    required String? callerAid,
  }) async {
    final all = await api.listArtifacts();
    final visible = [
      for (final a in all)
        if (!isHome(a.id)) a,
    ]..sort((a, b) => b.updatedAt.compareTo(a.updatedAt));
    return [
      for (final a in visible)
        {
          'id': a.id,
          'title': a.title,
          'description': a.description ?? '',
          'updatedAt': a.updatedAt,
          'version': a.currentVersion,
          'icon': resolveIcon(a),
          'self': callerAid != null && a.id == callerAid,
        },
    ];
  }

  // --- edit_apps.read ---

  Future<DeviceResult> _read(
    String callerAid,
    String reqId,
    List<Object?> args,
  ) async {
    if (args.isEmpty) {
      throw const _AppsError('bad_request', 'edit_apps.read takes a target ID.');
    }
    final target = await _loadEditableTarget(callerAid, args[0]);
    await _ensureEditConsent(
      callerAid: callerAid,
      callerTitle: target.callerTitle,
      target: target,
      action: const EditReadAction(),
    );
    final version = target.detail.artifact.currentVersion;
    final rawFiles = await api.readFiles(target.id, version);
    final files = <String, String>{
      for (final e in rawFiles.entries)
        if (e.key.toLowerCase() != 'clax.json') e.key: e.value,
    };
    final allFiles = [
      for (final path in (target.detail.current?.files.keys ?? files.keys))
        if (path.toLowerCase() != 'clax.json') path,
    ]..sort();
    return DeviceResult.ok(reqId, {
      'id': target.id,
      'title': target.detail.artifact.title,
      'description': target.detail.artifact.description ?? '',
      'icon': resolveIcon(target.detail.artifact),
      'version': version,
      'files': files,
      'allFiles': allFiles,
    });
  }

  // --- edit_apps.publish ---

  Future<DeviceResult> _publish(
    String callerAid,
    String reqId,
    List<Object?> args,
  ) async {
    if (args.length < 2) {
      throw const _AppsError(
        'bad_request',
        'edit_apps.publish takes a target ID and options.',
      );
    }
    final parsed = _parsePublishOptions(args[1]);
    final target = await _loadEditableTarget(callerAid, args[0]);

    // Fast stale-version check before prompting so the user isn't bothered on
    // an already-stale write.
    final current = target.detail.artifact.currentVersion;
    if (parsed.ifVersion != current) {
      throw _AppsError(
        'conflict',
        'App is now at version $current (expected ${parsed.ifVersion}).',
        extra: {'current': current},
      );
    }
    if (isUpdating(target.id) || isChanging(target.id)) {
      throw const _AppsError(
        'busy',
        'Target app is currently updating or being changed.',
      );
    }

    final affectedPaths = [
      ...?parsed.files?.keys,
    ]..sort();
    await _ensureEditConsent(
      callerAid: callerAid,
      callerTitle: target.callerTitle,
      target: target,
      action: EditPublishAction(affectedPaths),
    );

    final result = await hold(target.id, () async {
      if (isUpdating(target.id) || isChanging(target.id)) {
        throw const _AppsError(
          'busy',
          'Target app is currently updating or being changed.',
        );
      }
      final fresh = await _fetchLiveTarget(target.id);
      final freshVersion = fresh.artifact.currentVersion;
      if (parsed.ifVersion != freshVersion) {
        throw _AppsError(
          'conflict',
          'App is now at version $freshVersion (expected ${parsed.ifVersion}).',
          extra: {'current': freshVersion},
        );
      }

      final patchFiles = <String, String?>{...?parsed.files};
      final patchEntries = <String, FileEntry?>{};
      if (!patchFiles.containsKey('index.html')) {
        final indexBytes = await api.readFileBytes(
          target.id,
          parsed.ifVersion,
          'index.html',
        );
        if (indexBytes == null) {
          throw const _AppsError(
            'unavailable',
            'Could not read index.html of target app.',
          );
        }
        final existingType = fresh.current?.files['index.html']?.contentType;
        patchEntries['index.html'] = FileEntry.bytes(
          Uint8List.fromList(indexBytes),
          type: existingType,
        );
      }

      final callerLabel = target.callerTitle.trim().isEmpty
          ? 'another app'
          : target.callerTitle.trim();
      final label = _clamp(
        (parsed.label?.trim().isNotEmpty ?? false)
            ? parsed.label!.trim()
            : 'Edited by $callerLabel',
        maxLabelChars,
      );
      final note = _clamp(
        (parsed.note?.trim().isNotEmpty ?? false)
            ? 'Edited by $callerLabel: ${parsed.note!.trim()}'
            : 'Edited by $callerLabel',
        maxNoteChars,
      );

      return api.publishAsPage(
        target.id,
        PublishRequest(
          ifVersion: parsed.ifVersion,
          title: parsed.title,
          description: parsed.description,
          icon: parsed.icon,
          label: label,
          note: note,
          // Non-escalation invariant: always null so target's capabilities
          // stay completely untouched.
          capabilities: null,
          files: patchFiles,
          entries: patchEntries,
        ),
      );
    });

    return DeviceResult.ok(reqId, {
      'id': target.id,
      'version': result.version.n,
    });
  }

  // --- edit_apps.request ---

  Future<DeviceResult> _request(
    String callerAid,
    String reqId,
    List<Object?> args,
  ) async {
    if (args.length < 2) {
      throw const _AppsError(
        'bad_request',
        'edit_apps.request takes a target ID and {prompt}.',
      );
    }
    final promptText = _parseRequestPrompt(args[1]);
    if (!canRequestAgent()) {
      throw const _AppsError(
        'unavailable',
        'No AI backend or API key is configured.',
      );
    }
    final target = await _loadEditableTarget(callerAid, args[0]);

    // Mandatory per-request confirmation: NEVER auto-approved by standing
    // grants and NEVER writes a standing grant.
    await _serialized(() async {
      final choice = await prompt.askRequest(
        callerTitle: target.callerTitle,
        targetTitle: target.detail.artifact.title,
        prompt: promptText,
        extraCapabilities: target.extraCapabilities,
      );
      switch (choice) {
        case AppsConsentChoice.allowOnce:
        case AppsConsentChoice.allowAlways:
          return;
        case AppsConsentChoice.deny:
          throw const _AppsError('denied', 'Change request was cancelled.');
        case AppsConsentChoice.dismissed:
          throw const _AppsError(
            'dismissed',
            'Confirmation dialog was dismissed.',
          );
      }
    });

    final fresh = await _fetchLiveTarget(target.id);
    final thread = await api.createThread(
      target.id,
      version: fresh.artifact.currentVersion,
      body: promptText,
    );
    await api.sendThread(target.id, thread.id);
    onThreadSent?.call(target.id, thread.id);
    return DeviceResult.ok(reqId, {
      'id': target.id,
      'threadId': thread.id,
      'queued': true,
    });
  }

  // --- target loading, consent & validation helpers ---

  Future<_LoadedTarget> _loadEditableTarget(
    String callerAid,
    Object? rawId,
  ) async {
    if (rawId is! String || !_artifactIdRe.hasMatch(rawId)) {
      throw const _AppsError('bad_request', 'Invalid target app ID.');
    }
    if (rawId == callerAid) {
      throw const _AppsError(
        'bad_request',
        'Use artifact.publish to edit this app.',
      );
    }
    if (isHome(rawId)) {
      throw const _AppsError(
        'refused',
        'The home app cannot be edited by another app.',
      );
    }
    final detail = await _fetchLiveTarget(rawId);
    final callerDetail = await _fetchOptional(callerAid);
    final callerCaps = callerDetail?.artifact.capabilities ?? const {};
    final callerTitle = callerDetail?.artifact.title ?? '';
    final extra = extraTargetCapabilities(
      callerCaps,
      detail.artifact.capabilities,
    );
    return _LoadedTarget(
      id: rawId,
      detail: detail,
      callerTitle: callerTitle,
      extraCapabilities: extra,
    );
  }

  /// Loads [targetId] and verifies it exists, is not a hidden draft, and is
  /// not a `live` page.
  Future<ArtifactDetail> _fetchLiveTarget(String targetId) async {
    final listed = await api.listArtifacts();
    if (!listed.any((a) => a.id == targetId)) {
      throw const _AppsError('not_found', 'Target app not found.');
    }
    final ArtifactDetail detail;
    try {
      detail = await api.getArtifact(targetId);
    } on ClaxApiError catch (e) {
      if (e.isNotFound) {
        throw const _AppsError('not_found', 'Target app not found.');
      }
      rethrow;
    }
    if (detail.artifact.kind == 'live') {
      throw const _AppsError('refused', 'Live pages cannot be edited.');
    }
    return detail;
  }

  Future<ArtifactDetail?> _fetchOptional(String aid) async {
    try {
      return await api.getArtifact(aid);
    } on Object {
      return null;
    }
  }

  Future<String> _titleOf(String aid) async =>
      (await _fetchOptional(aid))?.artifact.title ?? '';

  Future<void> _ensureEditConsent({
    required String callerAid,
    required String callerTitle,
    required _LoadedTarget target,
    required EditConsentAction action,
  }) => _serialized(() async {
    final existing = grants.editGrant(callerAid, target.id);
    if (existing != null) {
      if (!existing.allowed) {
        throw const _AppsError(
          'denied',
          'Permission to edit this app was denied.',
        );
      }
      return;
    }
    final choice = await prompt.askEdit(
      callerTitle: callerTitle,
      targetTitle: target.detail.artifact.title,
      action: action,
      extraCapabilities: target.extraCapabilities,
    );
    switch (choice) {
      case AppsConsentChoice.allowOnce:
        return;
      case AppsConsentChoice.allowAlways:
        await grants.setEditGrant(callerAid, target.id, allowed: true);
        return;
      case AppsConsentChoice.deny:
        await grants.setEditGrant(callerAid, target.id, allowed: false);
        throw const _AppsError(
          'denied',
          'Permission to edit this app was denied.',
        );
      case AppsConsentChoice.dismissed:
        throw const _AppsError(
          'dismissed',
          'Permission dialog was dismissed.',
        );
    }
  });

  static _ParsedPublish _parsePublishOptions(Object? raw) {
    if (raw is! Map) {
      throw const _AppsError(
        'bad_request',
        'edit_apps.publish requires an options object.',
      );
    }
    final rawVer = raw['ifVersion'];
    final int? ifVersion = switch (rawVer) {
      final int n when n >= 1 => n,
      final double d when d >= 1 && d == d.roundToDouble() => d.toInt(),
      _ => null,
    };
    if (ifVersion == null) {
      throw const _AppsError(
        'bad_request',
        'ifVersion must be a positive integer.',
      );
    }

    Map<String, String?>? files;
    if (raw.containsKey('files') && raw['files'] != null) {
      final rawFiles = raw['files'];
      if (rawFiles is! Map) {
        throw const _AppsError('bad_request', 'files must be an object.');
      }
      if (rawFiles.length > maxPatchFiles) {
        throw const _AppsError(
          'bad_request',
          'At most $maxPatchFiles files may be edited in one publish.',
        );
      }
      files = <String, String?>{};
      var totalBytes = 0;
      for (final MapEntry(:key, :value) in rawFiles.entries) {
        if (key is! String) {
          throw const _AppsError('bad_request', 'File paths must be strings.');
        }
        if (key.toLowerCase() == 'clax.json') {
          throw const _AppsError(
            'refused',
            'Cannot edit clax.json of another app.',
          );
        }
        if (pathProblem(key, field: 'files') case final p?) {
          throw _AppsError('bad_request', p);
        }
        if (value == null) {
          if (key == 'index.html') {
            throw const _AppsError(
              'bad_request',
              'index.html cannot be deleted.',
            );
          }
          files[key] = null;
          continue;
        }
        if (value is! String) {
          throw _AppsError(
            'bad_request',
            'File content for $key must be a string or null.',
          );
        }
        final bytes = utf8.encode(value).length;
        if (bytes > maxFileBytes) {
          throw _AppsError(
            'bad_request',
            '$key exceeds the 2 MiB per-file limit.',
          );
        }
        totalBytes += bytes;
        if (totalBytes > maxTotalBytes) {
          throw const _AppsError(
            'bad_request',
            'Total patch size exceeds the 8 MiB limit.',
          );
        }
        if (key == appIconPath) {
          if (iconProblem(value) case final p?) {
            throw _AppsError('bad_request', p.message);
          }
        }
        files[key] = value;
      }
    }

    String? optString(String field, {int? maxChars, bool nonEmpty = false}) {
      if (!raw.containsKey(field) || raw[field] == null) return null;
      final v = raw[field];
      if (v is! String) {
        throw _AppsError('bad_request', '$field must be a string.');
      }
      if (nonEmpty && v.trim().isEmpty) {
        throw _AppsError('bad_request', '$field cannot be empty.');
      }
      if (maxChars != null && v.runes.length > maxChars) {
        throw _AppsError(
          'bad_request',
          '$field cannot exceed $maxChars characters.',
        );
      }
      return v;
    }

    final title = optString('title', maxChars: maxTitleChars, nonEmpty: true);
    final description = optString('description', maxChars: maxDescriptionChars);
    final icon = optString('icon', maxChars: maxIconMetaChars, nonEmpty: true);
    if (icon != null && _hasControlOrBidi(icon, allowNewlines: false)) {
      throw const _AppsError(
        'bad_request',
        'icon contains disallowed control characters.',
      );
    }
    final label = optString('label');
    final note = optString('note');

    return _ParsedPublish(
      ifVersion: ifVersion,
      files: files,
      title: title?.trim(),
      description: description,
      icon: icon?.trim(),
      label: label,
      note: note,
    );
  }

  static String _parseRequestPrompt(Object? raw) {
    if (raw is! Map || raw['prompt'] is! String) {
      throw const _AppsError(
        'bad_request',
        'edit_apps.request requires {prompt: string}.',
      );
    }
    final text = (raw['prompt'] as String).trim();
    final len = text.runes.length;
    if (len < 1 || len > maxPromptChars) {
      throw const _AppsError(
        'bad_request',
        'prompt must be 1 to $maxPromptChars characters.',
      );
    }
    if (_hasControlOrBidi(text, allowNewlines: true)) {
      throw const _AppsError(
        'bad_request',
        'prompt contains disallowed control or directional override characters.',
      );
    }
    return text;
  }

  static bool _hasControlOrBidi(String s, {required bool allowNewlines}) {
    for (final r in s.runes) {
      final asciiCtrl = r < 0x20 || r == 0x7f;
      if (asciiCtrl) {
        if (allowNewlines && (r == 0x09 || r == 0x0a || r == 0x0d)) continue;
        return true;
      }
      // Unicode bidi overrides, isolates, and directional marks that can spoof
      // what a confirmation dialog displays.
      if (r == 0x200e ||
          r == 0x200f ||
          (r >= 0x202a && r <= 0x202e) ||
          (r >= 0x2066 && r <= 0x2069)) {
        return true;
      }
    }
    return false;
  }

  static String _clamp(String s, int max) {
    final runes = s.runes.toList();
    if (runes.length <= max) return s;
    return String.fromCharCodes(runes.take(max));
  }
}

class _LoadedTarget {
  const _LoadedTarget({
    required this.id,
    required this.detail,
    required this.callerTitle,
    required this.extraCapabilities,
  });

  final String id;
  final ArtifactDetail detail;
  final String callerTitle;
  final List<String> extraCapabilities;
}

class _ParsedPublish {
  const _ParsedPublish({
    required this.ifVersion,
    required this.files,
    required this.title,
    required this.description,
    required this.icon,
    required this.label,
    required this.note,
  });

  final int ifVersion;
  final Map<String, String?>? files;
  final String? title;
  final String? description;
  final String? icon;
  final String? label;
  final String? note;
}

class _AppsError implements Exception {
  const _AppsError(this.code, this.message, {this.extra});
  final String code;
  final String message;
  final Map<String, Object?>? extra;
}
