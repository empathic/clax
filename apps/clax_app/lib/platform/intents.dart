import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

/// An App Intent or OS app shortcut the person ran in Clax from outside it:
/// - [CommentAppIntent]: comment mode on the top / last-used / newest app;
/// - [NewAppIntent]: open the New app sheet;
/// - [OpenAppIntent]: open a specific local Clax app by artifact ID.
@immutable
sealed class AppIntent {
  const AppIntent();

  /// The wire token carried on the `dev.empathic.clax/intents` channel.
  String get wire;

  /// An artifact ID: 12 lowercase Crockford base32 characters.
  static final _artifactId = RegExp(r'^[0-9a-hjkmnp-tv-z]{12}$');

  /// Strict `clax:` shortcut URLs (no authority credentials/port, no query,
  /// no fragment):
  /// - `clax:open/<aid>` or `clax://open/<aid>` (optional trailing `/`)
  /// - `clax:new` or `clax://new` (optional trailing `/`)
  /// - `clax:comment` or `clax://comment` (optional trailing `/`)
  static final _openUrl = RegExp(
    r'^[Cc][Ll][Aa][Xx]:(?://)?open/([0-9a-hjkmnp-tv-z]{12})/?$',
  );
  static final _newUrl = RegExp(r'^[Cc][Ll][Aa][Xx]:(?://)?new/?$');
  static final _commentUrl = RegExp(r'^[Cc][Ll][Aa][Xx]:(?://)?comment/?$');

  /// Whether [value] is a valid 12-character lowercase Crockford base32
  /// artifact ID.
  static bool isArtifactId(String value) => _artifactId.hasMatch(value);

  /// Parses a wire token (`'comment'`, `'new'`, `'open:<aid>'`), a strict
  /// `clax:` shortcut URL, or a `{action, artifact?}` map into an
  /// [AppIntent]; returns null for anything else.
  static AppIntent? parse(Object? raw) {
    if (raw is String) {
      if (raw == Intents.comment) return const CommentAppIntent();
      if (raw == Intents.newApp) return const NewAppIntent();
      if (raw.startsWith(Intents.openPrefix)) {
        final aid = raw.substring(Intents.openPrefix.length);
        return isArtifactId(aid) ? OpenAppIntent(aid) : null;
      }
      if (_openUrl.firstMatch(raw) case final m?) {
        return OpenAppIntent(m.group(1)!);
      }
      if (_newUrl.hasMatch(raw)) return const NewAppIntent();
      if (_commentUrl.hasMatch(raw)) return const CommentAppIntent();
      return null;
    }
    if (raw is Map) {
      final action = raw['action'];
      final artifact = raw['artifact'];
      return switch (action) {
        Intents.comment when artifact == null => const CommentAppIntent(),
        Intents.newApp when artifact == null => const NewAppIntent(),
        'open' when artifact is String && isArtifactId(artifact) =>
          OpenAppIntent(artifact),
        _ => null,
      };
    }
    return null;
  }
}

/// "Comment in Clax": enters comment mode on the app on top, the app used
/// last, or the newest app.
final class CommentAppIntent extends AppIntent {
  const CommentAppIntent();

  @override
  String get wire => Intents.comment;

  @override
  bool operator ==(Object other) => other is CommentAppIntent;

  @override
  int get hashCode => (CommentAppIntent).hashCode;

  @override
  String toString() => 'CommentAppIntent()';
}

/// "New app": opens Clax directly to the New app sheet.
final class NewAppIntent extends AppIntent {
  const NewAppIntent();

  @override
  String get wire => Intents.newApp;

  @override
  bool operator ==(Object other) => other is NewAppIntent;

  @override
  int get hashCode => (NewAppIntent).hashCode;

  @override
  String toString() => 'NewAppIntent()';
}

/// "Open app": opens the local Clax app [artifactId] directly.
final class OpenAppIntent extends AppIntent {
  const OpenAppIntent(this.artifactId);

  final String artifactId;

  @override
  String get wire => Intents.open(artifactId);

  @override
  bool operator ==(Object other) =>
      other is OpenAppIntent && other.artifactId == artifactId;

  @override
  int get hashCode => Object.hash(OpenAppIntent, artifactId);

  @override
  String toString() => 'OpenAppIntent($artifactId)';
}

/// The App Intents and OS app shortcuts the person runs in Clax from outside
/// it: Android launcher shortcuts and pinned icons, iOS Home Screen Quick
/// Actions, the Action Button, Control Center, Siri, Apple Shortcuts, macOS
/// Dock menu items, and `clax:` shortcut URLs.
abstract interface class Intents {
  /// "Comment in Clax": comment mode on the app on top, or on the app used
  /// last.
  static const comment = 'comment';

  /// "New app": opens the New app sheet.
  static const newApp = 'new';

  /// Prefix of the wire token for opening a specific app: `open:<aid>`.
  static const openPrefix = 'open:';

  /// Wire token for opening app [artifactId].
  static String open(String artifactId) => '$openPrefix$artifactId';

  /// Each intent run once [initial] has been asked, as it runs.
  /// Single-subscription; what arrives before the listener is kept for it.
  Stream<String> get intents;

  /// The intents run before Dart asked, oldest first: the one that
  /// launched Clax, if any. Asked once.
  Future<List<String>> initial();
}

/// [Intents] over the `dev.empathic.clax/intents` channel, served by
/// `IntentsChannel.kt` on Android, `IntentsChannel.swift` over `ClaxIntents`
/// on iOS, and `AppDelegate.swift` on macOS.
///
/// Dart to platform: `initial` → a list of intent wire tokens, those run so
/// far; after it the platform sends each later one itself. Platform to Dart:
/// `intent` with the intent's wire token.
class ChannelIntents implements Intents {
  ChannelIntents({this._channel = const MethodChannel(channelName)}) {
    _channel.setMethodCallHandler(_onCall);
  }

  static const channelName = 'dev.empathic.clax/intents';

  final MethodChannel _channel;
  final _intents = StreamController<String>();

  @override
  Future<List<String>> initial() async {
    Object? names;
    try {
      names = await _channel.invokeMethod<Object?>('initial');
    } on PlatformException {
      return const [];
    } on MissingPluginException {
      return const [];
    }
    return [
      if (names is List)
        for (final n in names)
          if (n is String && n.isNotEmpty) n,
    ];
  }

  Future<Object?> _onCall(MethodCall call) async {
    if (call.method == 'intent') {
      if (call.arguments case final String n when n.isNotEmpty) {
        _intents.add(n);
      }
    }
    return null;
  }

  @override
  Stream<String> get intents => _intents.stream;
}

/// [Intents] for tests: [launch] stands in for the intents run before
/// Dart asked, [run] and [runIntent] for ones run later.
class FakeIntents implements Intents {
  /// What [initial] answers.
  List<String> launch = const [];
  final _intents = StreamController<String>();

  /// The person ran the intent [name].
  void run(String name) => _intents.add(name);

  /// The person ran [intent].
  void runIntent(AppIntent intent) => run(intent.wire);

  @override
  Future<List<String>> initial() async => launch;

  @override
  Stream<String> get intents => _intents.stream;
}
