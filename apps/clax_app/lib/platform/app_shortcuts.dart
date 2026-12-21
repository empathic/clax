import 'dart:async';
import 'dart:math' as math;
import 'dart:ui' as ui;

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_svg/flutter_svg.dart';

import '../clax/api.dart';
import '../home/home_host.dart';
import '../home/home_layout.dart';
import '../ui/launcher.dart' show EmojiFace, MonogramFace, tileFace, tileHue;

/// Maximum number of local Clax apps synced to the platform's shortcut layer
/// (Android dynamic/pinned reconciliation, iOS AppIntents entities, macOS Dock
/// menu).
const maxSyncedShortcutApps = 100;

/// One local Clax app serialized to the platform's OS shortcut surface
/// (`dev.empathic.clax/shortcuts`).
@immutable
final class AppShortcutItem {
  const AppShortcutItem({
    required this.id,
    required this.title,
    required this.starred,
    required this.monogram,
    required this.hue,
    this.emoji,
    this.iconPng,
  });

  final String id;
  final String title;
  final bool starred;
  final String monogram;
  final String? emoji;
  final int hue;
  final Uint8List? iconPng;

  Map<String, Object?> toMap() => {
    'id': id,
    'title': title,
    'starred': starred,
    'monogram': monogram,
    'emoji': emoji,
    'hue': hue,
    if (iconPng != null) 'iconPng': iconPng,
  };

  @override
  bool operator ==(Object other) =>
      other is AppShortcutItem &&
      other.id == id &&
      other.title == title &&
      other.starred == starred &&
      other.monogram == monogram &&
      other.emoji == emoji &&
      other.hue == hue &&
      listEquals(other.iconPng, iconPng);

  @override
  int get hashCode => Object.hash(
    id,
    title,
    starred,
    monogram,
    emoji,
    hue,
    iconPng == null ? null : Object.hashAll(iconPng!),
  );

  @override
  String toString() =>
      'AppShortcutItem($id, "$title", starred: $starred, monogram: $monogram, '
      'emoji: $emoji, hue: $hue, png: ${iconPng?.length ?? 0}B)';
}

/// Platform bridge for dynamic OS app shortcuts and home-screen pinning.
abstract interface class AppShortcuts {
  /// Updates the OS's dynamic shortcuts / shortcut entities with [apps],
  /// ordered by priority (starred first, then most recently used/updated).
  Future<void> sync(List<AppShortcutItem> apps);

  /// Whether the platform supports pinning an individual Clax app directly to
  /// the home screen (Android launchers supporting `requestPinShortcut`).
  Future<bool> canPin();

  /// Asks the platform launcher to pin [app] to the home screen; returns
  /// whether the launcher accepted the request.
  Future<bool> pin(AppShortcutItem app);
}

/// [AppShortcuts] over the `dev.empathic.clax/shortcuts` channel, served by
/// `ShortcutsChannel.kt` on Android, `IntentsChannel.swift` on iOS, and
/// `AppDelegate.swift` on macOS.
class ChannelAppShortcuts implements AppShortcuts {
  ChannelAppShortcuts({this._channel = const MethodChannel(channelName)});

  static const channelName = 'dev.empathic.clax/shortcuts';

  final MethodChannel _channel;

  @override
  Future<void> sync(List<AppShortcutItem> apps) async {
    try {
      await _channel.invokeMethod<void>('sync', {
        'apps': [for (final a in apps) a.toMap()],
      });
    } on PlatformException {
      // Best-effort: never fail the app if the launcher rejects a shortcut sync.
    } on MissingPluginException {
      // Unsupported platform or widget test without native handler.
    }
  }

  @override
  Future<bool> canPin() async {
    try {
      return await _channel.invokeMethod<bool>('canPin') == true;
    } on PlatformException {
      return false;
    } on MissingPluginException {
      return false;
    }
  }

  @override
  Future<bool> pin(AppShortcutItem app) async {
    try {
      return await _channel.invokeMethod<bool>('pin', app.toMap()) == true;
    } on PlatformException {
      return false;
    } on MissingPluginException {
      return false;
    }
  }
}

/// In-memory [AppShortcuts] for unit and widget tests.
class FakeAppShortcuts implements AppShortcuts {
  FakeAppShortcuts({
    this.pinSupported = false,
    this.pinResult = true,
    this.onSync,
  });

  bool pinSupported;
  bool pinResult;
  final Future<void> Function(List<AppShortcutItem> apps)? onSync;

  final List<List<AppShortcutItem>> synced = [];
  final List<AppShortcutItem> pinned = [];

  @override
  Future<void> sync(List<AppShortcutItem> apps) async {
    final copy = List<AppShortcutItem>.unmodifiable(apps);
    synced.add(copy);
    if (onSync case final fn?) await fn(copy);
  }

  @override
  Future<bool> canPin() async => pinSupported;

  @override
  Future<bool> pin(AppShortcutItem app) async {
    pinned.add(app);
    return pinResult;
  }
}

/// Ranks [summaries] deterministically for OS app shortcuts:
/// 1. Starred apps first, preserving [starred] order (ignoring IDs not in
///    [summaries]);
/// 2. Remaining apps ordered by descending `max(openedAt[id], updatedAt)`,
///    breaking ties by their original order in [summaries];
/// 3. Capped at [limit] entries.
List<({ArtifactSummary app, bool starred})> selectShortcutApps({
  required List<ArtifactSummary> summaries,
  required List<String> starred,
  Map<String, DateTime> openedAt = const {},
  int limit = maxSyncedShortcutApps,
}) {
  if (limit <= 0 || summaries.isEmpty) return const [];
  final byId = {for (final a in summaries) a.id: a};
  final out = <({ArtifactSummary app, bool starred})>[];
  final seen = <String>{};
  for (final id in starred) {
    if (byId[id] case final app? when seen.add(id)) {
      out.add((app: app, starred: true));
      if (out.length >= limit) return out;
    }
  }

  DateTime activityOf(ArtifactSummary app) {
    final updated =
        DateTime.tryParse(app.updatedAt) ??
        DateTime.fromMillisecondsSinceEpoch(0, isUtc: true);
    final opened = openedAt[app.id];
    return opened != null && opened.isAfter(updated) ? opened : updated;
  }

  final remaining =
      [
        for (final (i, app) in summaries.indexed)
          if (!seen.contains(app.id)) (index: i, app: app, at: activityOf(app)),
      ]..sort((a, b) {
        final c = b.at.compareTo(a.at);
        return c != 0 ? c : a.index.compareTo(b.index);
      });

  for (final entry in remaining) {
    out.add((app: entry.app, starred: false));
    if (out.length >= limit) break;
  }
  return out;
}

/// Builds an [AppShortcutItem] from [app] using the same tile face and hue
/// rules as the home screen.
AppShortcutItem buildShortcutItem(
  ArtifactSummary app, {
  required bool starred,
  Uint8List? iconPng,
}) {
  final trimmed = app.title.trim();
  final title = trimmed.isEmpty ? 'Untitled app' : trimmed;
  final fallbackMonogram = _monogramOf(title);
  final (emoji, monogram) = switch (tileFace(app)) {
    EmojiFace(:final emoji) => (emoji, fallbackMonogram),
    MonogramFace(:final letters) => (
      null,
      trimmed.isEmpty ? fallbackMonogram : letters,
    ),
    _ => (null, fallbackMonogram),
  };
  return AppShortcutItem(
    id: app.id,
    title: title,
    starred: starred,
    monogram: monogram,
    emoji: emoji,
    hue: tileHue(app.id),
    iconPng: iconPng,
  );
}

String _monogramOf(String title) {
  final words = title.trim().split(RegExp(r'\s+')).where((w) => w.isNotEmpty);
  if (words.isEmpty) return '?';
  return words.take(2).map((w) => w.characters.first.toUpperCase()).join();
}

/// Rasterizes cleaned [svg] into a square [size]×[size] PNG for Android
/// adaptive shortcut icons, disposing all GPU/raster resources before
/// returning. Returns null if [svg] cannot be rendered.
Future<Uint8List?> renderSvgIconPng(String svg, {int size = 144}) async {
  if (svg.trim().isEmpty || size <= 0) return null;
  PictureInfo? info;
  ui.Picture? scaled;
  ui.Image? image;
  try {
    info = await vg.loadPicture(SvgStringLoader(svg), null);
    final src = info.size;
    if (!src.width.isFinite ||
        !src.height.isFinite ||
        src.width <= 0 ||
        src.height <= 0) {
      return null;
    }
    final recorder = ui.PictureRecorder();
    final canvas = ui.Canvas(recorder);
    final target = size.toDouble();
    final scale = math.min(target / src.width, target / src.height);
    final dx = (target - src.width * scale) / 2;
    final dy = (target - src.height * scale) / 2;
    canvas
      ..translate(dx, dy)
      ..scale(scale, scale)
      ..drawPicture(info.picture);
    scaled = recorder.endRecording();
    image = await scaled.toImage(size, size);
    final bytes = await image.toByteData(format: ui.ImageByteFormat.png);
    return bytes?.buffer.asUint8List();
  } on Object {
    return null;
  } finally {
    image?.dispose();
    scaled?.dispose();
    info?.picture.dispose();
  }
}

/// Keeps OS app shortcuts synchronized with [HomeHost], [HomeLayout],
/// [AppIcons], live `layout/main` document updates, and in-session app opens.
///
/// - Never calls [AppShortcuts.sync] before [HomeHost.summaries] is loaded
///   (non-null), so startup never wipes existing OS shortcuts.
/// - Deduplicates sync calls by a structural fingerprint over the ranked items
///   and top-slot SVGs, ignoring unrelated [HomeHost] notifications (unread
///   count, search query, build/make progress).
/// - Serializes overlapping syncs and coalesces bursts to the latest snapshot.
class AppShortcutsSync {
  AppShortcutsSync({
    required this.host,
    required this.shortcuts,
    ClaxStream? stream,
    this.renderSvgPng,
    this.includeIcons = false,
    this.iconSlots = 4,
    this.limit = maxSyncedShortcutApps,
  }) : _stream = stream ?? host.stream {
    host.addListener(_onHost);
    host.icons?.addListener(_onChanged);
    _followLayout(host.layout);
    _watchLayoutDocs();
    if (host.summaries != null) _scheduleSync();
  }

  final HomeHost host;
  final AppShortcuts shortcuts;
  final ClaxStream _stream;
  final Future<Uint8List?> Function(String svg)? renderSvgPng;
  final bool includeIcons;
  final int iconSlots;
  final int limit;

  HomeLayout? _layout;
  String? _watchedHomeAid;
  StreamSubscription<StreamEvent>? _streamSub;
  final _openedAt = <String, DateTime>{};
  final _pngCache = <String, ({String svg, Uint8List? png})>{};
  String? _lastFingerprint;
  var _inFlight = false;
  var _dirty = false;
  var _dead = false;

  /// Records that the person opened app [aid] at [at], updating recency
  /// ranking and triggering a sync if the shortcut list changes.
  void recordOpen(String aid, DateTime at) {
    if (_dead) return;
    final prev = _openedAt[aid];
    if (prev != null && !at.isAfter(prev)) return;
    _openedAt[aid] = at;
    _scheduleSync();
  }

  /// Forces an immediate resync of the current apps (for example after a stale
  /// shortcut hit a 404).
  void syncNow() {
    if (_dead) return;
    _lastFingerprint = null;
    _scheduleSync();
  }

  /// Reloads the home layout (picking up any starred/open changes written by
  /// the home app) and resyncs if anything changed.
  void refreshLayout() {
    if (_dead) return;
    _followLayout(host.layout);
    _watchLayoutDocs();
    if (host.summaries != null) {
      unawaited(_layout?.load(host.state.apps));
      _scheduleSync();
    }
  }

  void _onHost() {
    if (_dead) return;
    _followLayout(host.layout);
    _watchLayoutDocs();
    _scheduleSync();
  }

  void _onChanged() {
    if (_dead) return;
    _scheduleSync();
  }

  void _followLayout(HomeLayout? layout) {
    if (identical(layout, _layout)) return;
    _layout?.removeListener(_onChanged);
    _layout = layout;
    layout?.addListener(_onChanged);
  }

  void _watchLayoutDocs() {
    final homeAid = host.settings.homeAppId;
    if (homeAid == null || homeAid == _watchedHomeAid) return;
    _watchedHomeAid = homeAid;
    final topic = 'docs:$homeAid';
    _streamSub ??= _stream.events.listen(
      _onStreamEvent,
      onError: (Object _) {},
    );
    unawaited(_stream.subscribe([topic]).catchError((Object _) {}));
  }

  void _onStreamEvent(StreamEvent e) {
    if (_dead) return;
    final homeAid = _watchedHomeAid;
    if (homeAid == null) return;
    final topic = 'docs:$homeAid';
    final isLayoutDoc =
        e.topic == topic && e.type == 'doc' && e.data['path'] == layoutPath;
    final isResync = e.type == 'resync' && e.data['topic'] == topic;
    if ((isLayoutDoc || isResync) && host.summaries != null) {
      _followLayout(host.layout);
      unawaited(_layout?.load(host.state.apps));
    }
  }

  void _scheduleSync() {
    if (_dead) return;
    if (_inFlight) {
      _dirty = true;
      return;
    }
    unawaited(_drain());
  }

  Future<void> _drain() async {
    _inFlight = true;
    try {
      do {
        _dirty = false;
        await _syncOnce();
      } while (_dirty && !_dead);
    } finally {
      _inFlight = false;
    }
  }

  Future<void> _syncOnce() async {
    if (_dead) return;
    final summaries = host.summaries;
    if (summaries == null) return;

    final liveIds = {for (final a in summaries) a.id};
    _pngCache.removeWhere((id, _) => !liveIds.contains(id));

    final mergedOpened = <String, DateTime>{...?_layout?.lastOpened};
    for (final MapEntry(:key, :value) in _openedAt.entries) {
      final prev = mergedOpened[key];
      if (prev == null || value.isAfter(prev)) mergedOpened[key] = value;
    }

    final ranked = selectShortcutApps(
      summaries: summaries,
      starred: _layout?.sections.starred ?? const [],
      openedAt: mergedOpened,
      limit: limit,
    );

    final buf = StringBuffer();
    for (var i = 0; i < ranked.length; i++) {
      final (:app, :starred) = ranked[i];
      final base = buildShortcutItem(app, starred: starred);
      final svg = includeIcons && i < iconSlots
          ? host.icons?.svgOf(app.id) ?? ''
          : '';
      buf
        ..write(base.id)
        ..write('\x1f')
        ..write(base.title)
        ..write('\x1f')
        ..write(starred ? '1' : '0')
        ..write('\x1f')
        ..write(base.emoji ?? '')
        ..write('\x1f')
        ..write(base.monogram)
        ..write('\x1f')
        ..write(base.hue)
        ..write('\x1f')
        ..write(svg)
        ..write('\x1e');
    }
    final fingerprint = buf.toString();
    if (fingerprint == _lastFingerprint) return;

    final items = <AppShortcutItem>[];
    for (var i = 0; i < ranked.length; i++) {
      final (:app, :starred) = ranked[i];
      Uint8List? png;
      if (includeIcons && i < iconSlots && renderSvgPng != null) {
        final svg = host.icons?.svgOf(app.id);
        if (svg != null) {
          final cached = _pngCache[app.id];
          if (cached != null && cached.svg == svg) {
            png = cached.png;
          } else {
            png = await renderSvgPng!(svg);
            if (_dead) return;
            _pngCache[app.id] = (svg: svg, png: png);
          }
        }
      }
      items.add(buildShortcutItem(app, starred: starred, iconPng: png));
    }

    if (_dead) return;
    if (_dirty) {
      // Newer state arrived while rasterizing icons; skip the stale sync and
      // let the outer loop compute the latest snapshot immediately.
      return;
    }
    _lastFingerprint = fingerprint;
    try {
      await shortcuts.sync(items);
    } on Object {
      // Best-effort: platform rejections must not crash the sync loop.
    }
  }

  void dispose() {
    _dead = true;
    host.removeListener(_onHost);
    _layout?.removeListener(_onChanged);
    host.icons?.removeListener(_onChanged);
    unawaited(_streamSub?.cancel());
    _pngCache.clear();
  }
}
