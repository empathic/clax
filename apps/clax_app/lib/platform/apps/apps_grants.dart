/// Persistent runtime grants for the `apps` and `edit_apps` capabilities,
/// stored in `<support>/apps-grants.json` (or in memory for tests).
///
/// - `apps.list`: per-caller Allow or Don't allow decision.
/// - `edit_apps.read` / `edit_apps.publish`: per-`(caller, target)` pair
///   Allow or Don't allow decision.
/// - `edit_apps.request` never reads or writes grants (always confirms).
library;

import 'dart:async';
import 'dart:convert';
import 'dart:io';

import '../clock.dart';

/// A stored Allow or Don't allow decision and when the owner made it.
class AppsDecision {
  const AppsDecision({required this.allowed, required this.at});

  final bool allowed;
  final DateTime at;

  @override
  bool operator ==(Object other) =>
      other is AppsDecision && other.allowed == allowed && other.at == at;

  @override
  int get hashCode => Object.hash(allowed, at);

  @override
  String toString() => 'AppsDecision(allowed: $allowed, at: $at)';
}

/// Persistent or in-memory store for `apps` and `edit_apps` runtime grants.
///
/// File schema (version 1):
/// ```json
/// {
///   "version": 1,
///   "list": { "<callerAid>": { "allowed": true, "at": "<ISO UTC>" } },
///   "edit": { "<callerAid>": { "<targetAid>": { "allowed": true, "at": "<ISO UTC>" } } }
/// }
/// ```
class AppsGrantStore {
  /// Backed by an atomic JSON file at [file] (`<support>/apps-grants.json`).
  AppsGrantStore.file(File this.file, {this.clock = const SystemClock()}) {
    _load();
  }

  /// Kept in memory only, for tests and fallbacks.
  AppsGrantStore.memory({this.clock = const SystemClock()}) : file = null;

  final File? file;
  final Clock clock;

  final _list = <String, AppsDecision>{};
  final _edit = <String, Map<String, AppsDecision>>{};
  final _changes = StreamController<void>.broadcast();

  /// Fires on every grant or denial mutation.
  Stream<void> get changes => _changes.stream;

  AppsDecision? listGrant(String callerAid) => _list[callerAid];

  Future<void> setListGrant(String callerAid, {required bool allowed}) async {
    _list[callerAid] = AppsDecision(allowed: allowed, at: clock.now().toUtc());
    _save();
    _notify();
  }

  Future<void> clearListGrant(String callerAid) async {
    if (_list.remove(callerAid) == null) return;
    _save();
    _notify();
  }

  AppsDecision? editGrant(String callerAid, String targetAid) =>
      _edit[callerAid]?[targetAid];

  Future<void> setEditGrant(
    String callerAid,
    String targetAid, {
    required bool allowed,
  }) async {
    (_edit[callerAid] ??= {})[targetAid] = AppsDecision(
      allowed: allowed,
      at: clock.now().toUtc(),
    );
    _save();
    _notify();
  }

  Future<void> clearEditGrant(String callerAid, String targetAid) async {
    final targets = _edit[callerAid];
    if (targets == null || targets.remove(targetAid) == null) return;
    if (targets.isEmpty) _edit.remove(callerAid);
    _save();
    _notify();
  }

  /// Outgoing edit grants and denials recorded for [callerAid].
  Map<String, AppsDecision> editTargetsOf(String callerAid) =>
      Map.unmodifiable(_edit[callerAid] ?? const {});

  /// Incoming edit grants and denials referencing [targetAid].
  Map<String, AppsDecision> editorsOf(String targetAid) => Map.unmodifiable({
    for (final MapEntry(key: caller, value: targets) in _edit.entries)
      caller: ?targets[targetAid],
  });

  /// Removes every list and edit grant referencing [aid] on either side
  /// (caller or target), e.g. when app [aid] is deleted.
  Future<void> forget(String aid) async {
    var changed = _list.remove(aid) != null;
    if (_edit.remove(aid) != null) changed = true;
    final emptyCallers = <String>[];
    for (final MapEntry(key: caller, value: targets) in _edit.entries) {
      if (targets.remove(aid) != null) {
        changed = true;
        if (targets.isEmpty) emptyCallers.add(caller);
      }
    }
    for (final caller in emptyCallers) {
      _edit.remove(caller);
    }
    if (!changed) return;
    _save();
    _notify();
  }

  void dispose() {
    if (!_changes.isClosed) unawaited(_changes.close());
  }

  void _notify() {
    if (!_changes.isClosed) _changes.add(null);
  }

  static AppsDecision? _parseDecision(Object? raw) {
    if (raw is! Map) return null;
    final allowed = raw['allowed'];
    final atRaw = raw['at'];
    if (allowed is! bool || atRaw is! String) return null;
    final at = DateTime.tryParse(atRaw);
    if (at == null) return null;
    return AppsDecision(allowed: allowed, at: at.toUtc());
  }

  void _load() {
    final f = file;
    if (f == null) return;
    final Object? decoded;
    try {
      decoded = jsonDecode(f.readAsStringSync());
    } on FileSystemException {
      return;
    } on FormatException {
      return;
    }
    if (decoded is! Map) return;
    if (decoded['list'] case final Map<Object?, Object?> listMap) {
      for (final MapEntry(:key, :value) in listMap.entries) {
        if (key is String) {
          if (_parseDecision(value) case final d?) _list[key] = d;
        }
      }
    }
    if (decoded['edit'] case final Map<Object?, Object?> editMap) {
      for (final MapEntry(key: caller, value: targets) in editMap.entries) {
        if (caller is! String || targets is! Map) continue;
        final parsed = <String, AppsDecision>{};
        for (final MapEntry(key: target, value: raw) in targets.entries) {
          if (target is String) {
            if (_parseDecision(raw) case final d?) parsed[target] = d;
          }
        }
        if (parsed.isNotEmpty) _edit[caller] = parsed;
      }
    }
  }

  void _save() {
    final f = file;
    if (f == null) return;
    f.parent.createSync(recursive: true);
    final tmp = File('${f.path}.tmp');
    tmp.writeAsStringSync(
      jsonEncode({
        'version': 1,
        'list': {
          for (final MapEntry(:key, :value) in _list.entries)
            key: {
              'allowed': value.allowed,
              'at': value.at.toUtc().toIso8601String(),
            },
        },
        'edit': {
          for (final MapEntry(key: caller, value: targets) in _edit.entries)
            if (targets.isNotEmpty)
              caller: {
                for (final MapEntry(key: target, value: d) in targets.entries)
                  target: {
                    'allowed': d.allowed,
                    'at': d.at.toUtc().toIso8601String(),
                  },
              },
        },
      }),
      flush: true,
    );
    tmp.renameSync(f.path);
  }
}
