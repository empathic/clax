/// An app bundle's `manifest.json` (bundles spec §4.2): its schema, the
/// rules the schema cannot say, and the writer's byte form.
library;

import 'dart:convert';
import 'dart:math';
import 'dart:typed_data';

import 'content_hash.dart';

/// Why a bundle was refused. [code] is one of `too_large`, `not_a_bundle`,
/// `too_new`, `bad_manifest`, `bad_signature`, `bad_file`, `bad_seed`,
/// `not_shareable`, `contract_required`; [message] says which rule, for
/// logs and Details.
class BundleError implements Exception {
  const BundleError(this.code, this.message);

  final String code;
  final String message;

  @override
  String toString() => 'BundleError($code): $message';
}

/// The newest bundle format this Clax reads, and the one it writes: 2,
/// whose manifest names the root contract (`contract`). A format-1
/// manifest, from before root contracts, names none: it is still read (an
/// export kept from then, a public copy's history) but never written, and
/// a Clax that reads only format 1 answers a format-2 bundle `too_new`.
const bundleFormat = 2;

/// The bundle format from before root contracts, which has no `contract`.
const legacyBundleFormat = 1;

/// At most this many files in a bundle.
const maxBundleFiles = 512;

/// At most this many bytes in one file.
const maxFileBytes = 16 * 1024 * 1024;

/// At most this many bytes in all of a bundle's files.
const maxFilesBytes = 64 * 1024 * 1024;

/// At most this many bytes of `seed.jsonl`.
const maxSeedBytes = 8 * 1024 * 1024;

/// At most this many seed documents.
const maxSeedDocs = 2000;

final _pathRe = RegExp(
  r'^(?!.*(//|/$|(^|/)\.{1,2}(/|$)))[A-Za-z0-9_][A-Za-z0-9_.\-/]{0,199}$',
);
final _lineageRe = RegExp(r'^l_[a-z2-7]{26}$');
final _wordRe = RegExp(r'^[a-z][a-z0-9-]{0,31}$');
final _prefixedHashRe = RegExp(r'^sha256:[0-9a-f]{64}$');
final _hashRe = RegExp(r'^[0-9a-f]{64}$');
final _keyRe = RegExp(r'^[A-Za-z0-9_-]{43}$');
final _contractRe = RegExp(r'^clax@(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$');
final _versionRe = RegExp(r'^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$');

/// Whether [path] is a valid bundle file path (§6.3): relative,
/// `/`-separated, ASCII letters, digits and `_ . - /`, no empty, `.` or
/// `..` segment, not starting with `.`, at most 200 bytes.
bool isBundlePath(String path) => _pathRe.hasMatch(path);

/// One file's entry in the manifest.
class ManifestFile {
  const ManifestFile({
    required this.sha256,
    required this.size,
    required this.type,
  });

  /// Lower-case hex SHA-256 of the bytes.
  final String sha256;
  final int size;

  /// The content type the file is published with.
  final String type;
}

/// The manifest's `icon`.
class ManifestIcon {
  const ManifestIcon({required this.svg, required this.word});

  /// `icon.svg` when the bundle carries that file, else null.
  final String? svg;

  /// The icon word, or null.
  final String? word;
}

/// The manifest's `seed`: the hash, size and line count of `seed.jsonl`.
class ManifestSeed {
  const ManifestSeed({
    required this.sha256,
    required this.size,
    required this.docs,
  });

  final String sha256;
  final int size;
  final int docs;
}

/// The manifest's `author`.
class ManifestAuthor {
  const ManifestAuthor({required this.key, required this.name});

  /// The raw Ed25519 public key, base64url without padding.
  final String key;

  /// The sender's own name for themselves, or null.
  final String? name;
}

/// The manifest's `forked_from`: the lineage, version and key a fork was
/// made from.
class ForkedFrom {
  const ForkedFrom({
    required this.lineage,
    required this.version,
    required this.key,
  });

  final String lineage;
  final int version;
  final String key;
}

/// One seed document: its path and its data.
class SeedDoc {
  const SeedDoc(this.path, this.data);

  final String path;
  final Map<String, Object?> data;
}

/// A parsed, valid `manifest.json`.
class Manifest {
  /// A manifest from its fields, checked as [parse] checks a read one.
  Manifest({
    required this.lineage,
    required this.version,
    required this.title,
    required this.icon,
    required this.contract,
    required this.capabilities,
    required this.kit,
    required Map<String, ManifestFile> files,
    required this.contentSha256,
    required this.seed,
    required this.author,
    required this.forkedFrom,
  }) : files = Map.unmodifiable(files) {
    _checkJson(toJson());
  }

  Manifest._(
    this.lineage,
    this.version,
    this.title,
    this.icon,
    this.contract,
    this.capabilities,
    this.kit,
    this.files,
    this.contentSha256,
    this.seed,
    this.author,
    this.forkedFrom,
  );

  /// Parses and checks [bytes] (§4.2 and its further rules). Throws
  /// [BundleError]: `too_new` for a format above [bundleFormat],
  /// `not_shareable` for `db.read` or `db.share`, else `bad_manifest`
  /// (among them a format-2 manifest without `contract` and a format-1
  /// manifest with one).
  static Manifest parse(Uint8List bytes) {
    if (bytes.length >= 3 &&
        bytes[0] == 0xef &&
        bytes[1] == 0xbb &&
        bytes[2] == 0xbf) {
      throw _bad('manifest.json starts with a byte order mark');
    }
    final Object? json;
    try {
      json = jsonDecode(utf8.decode(bytes));
    } on FormatException catch (e) {
      throw _bad('manifest.json is not UTF-8 JSON: ${e.message}');
    }
    return _checkJson(json);
  }

  /// [bundleFormat] for a manifest that names a [contract], else
  /// [legacyBundleFormat].
  int get format => contract == null ? legacyBundleFormat : bundleFormat;
  final String lineage;
  final int version;
  final String title;
  final ManifestIcon icon;

  /// The root contract the app is written against (`clax@1.0`), as
  /// `clax.json`'s `contract`: an install or update publishes it with the
  /// files. Present exactly in format 2; null in a format-1 bundle, made
  /// before root contracts, which is read (an export kept from then, a
  /// public copy's history) but not installed or taken as an update
  /// ([declaredContract]).
  final String? contract;

  /// The version's full capability declaration, passed to the daemon
  /// unchanged: each capability's config may name the capability
  /// `version` it is written against, as in `clax.json`.
  final Map<String, Object?> capabilities;

  /// The content hash of the files under `kit/`, or null.
  final String? kit;

  /// Path to entry.
  final Map<String, ManifestFile> files;

  /// `sha256:` and the hex content hash (§4.5).
  final String contentSha256;
  final ManifestSeed? seed;
  final ManifestAuthor author;
  final ForkedFrom? forkedFrom;

  /// The manifest as JSON, keys in the schema's `required` order and
  /// `files` in byte order of path.
  Map<String, Object?> toJson() => {
    'format': format,
    'lineage': lineage,
    'version': version,
    'title': title,
    'icon': {'svg': icon.svg, 'word': icon.word},
    'contract': ?contract,
    'capabilities': capabilities,
    'kit': kit,
    'files': {
      for (final p in files.keys.toList()..sort(compareUtf8))
        p: {
          'sha256': files[p]!.sha256,
          'size': files[p]!.size,
          'type': files[p]!.type,
        },
    },
    'content_sha256': contentSha256,
    'seed': switch (seed) {
      null => null,
      final s => {'sha256': s.sha256, 'size': s.size, 'docs': s.docs},
    },
    'author': {'key': author.key, 'name': author.name},
    'forked_from': switch (forkedFrom) {
      null => null,
      final f => {'lineage': f.lineage, 'version': f.version, 'key': f.key},
    },
  };

  /// The writer's bytes: UTF-8, [toJson]'s key order, two spaces of
  /// indentation, `\n` line ends and a final `\n`.
  Uint8List encode() => Uint8List.fromList(
    utf8.encode('${const JsonEncoder.withIndent('  ').convert(toJson())}\n'),
  );
}

BundleError _bad(String message) => BundleError('bad_manifest', message);

Map<String, Object?> _object(
  Object? v,
  String what,
  List<String> required, {
  bool closed = true,
  List<String> optional = const [],
}) {
  if (v is! Map<String, Object?>) throw _bad('$what is not an object');
  for (final k in required) {
    if (!v.containsKey(k)) throw _bad('$what has no "$k"');
  }
  if (closed) {
    for (final k in v.keys) {
      if (!required.contains(k) && !optional.contains(k)) {
        throw _bad('$what has an unknown key "$k"');
      }
    }
  }
  return v;
}

/// [m]'s root contract, which an install or update publishes. Throws
/// [BundleError] `contract_required` for a format-1 bundle, made before
/// root contracts: every new version declares one, and a bundle that names
/// none says nothing about which contract its code was written against.
String declaredContract(Manifest m) =>
    m.contract ??
    (throw const BundleError(
      'contract_required',
      'The bundle names no root contract: it was made by an older Clax',
    ));

String _string(Object? v, String what, {RegExp? re, int? min, int? max}) {
  if (v is! String) throw _bad('$what is not a string');
  final n = v.runes.length;
  if ((min != null && n < min) ||
      (max != null && n > max) ||
      (re != null && !re.hasMatch(v))) {
    throw _bad('$what is not valid');
  }
  return v;
}

String? _stringOrNull(
  Object? v,
  String what, {
  RegExp? re,
  int? min,
  int? max,
}) => v == null ? null : _string(v, what, re: re, min: min, max: max);

int _int(Object? v, String what, int min, [int? max]) {
  if (v is! int || v < min || (max != null && v > max)) {
    throw _bad('$what is not an integer in range');
  }
  return v;
}

Manifest _checkJson(Object? json) {
  if (json is! Map<String, Object?>) {
    throw _bad('manifest.json is not an object');
  }
  final format = json['format'];
  if (format is int && format > bundleFormat) {
    throw const BundleError(
      'too_new',
      'Made by a newer Clax: update Clax to open it',
    );
  }
  if (format is! int ||
      (format != bundleFormat && format != legacyBundleFormat)) {
    throw _bad('format is not $legacyBundleFormat or $bundleFormat');
  }
  // Format 2 adds `contract`, and only format 2 has it.
  final m = _object(json, 'the manifest', [
    'format', 'lineage', 'version', 'title', 'icon', 'capabilities', 'kit',
    'files', 'content_sha256', 'seed', 'author', 'forked_from', //
    if (format == bundleFormat) 'contract',
  ]);

  final iconJson = _object(m['icon'], 'icon', const ['svg', 'word']);
  final svg = iconJson['svg'];
  if (svg != null && svg != 'icon.svg') throw _bad('icon.svg is not valid');
  final icon = ManifestIcon(
    svg: svg as String?,
    word: _stringOrNull(iconJson['word'], 'icon.word', re: _wordRe),
  );

  final caps = m['capabilities'];
  if (caps is! Map<String, Object?>) {
    throw _bad('capabilities is not an object');
  }
  if (!withinJsonDepth(caps)) {
    throw _bad('capabilities nests deeper than $maxJsonDepth levels');
  }
  final contract = format == bundleFormat
      ? _string(m['contract'], 'contract', re: _contractRe)
      : null;
  for (final MapEntry(:key, :value) in caps.entries) {
    if (value case {'version': final Object? v}) {
      if (contract == null) {
        throw _bad('capabilities.$key names a version but there is no contract');
      }
      _string(v, 'capabilities.$key.version', re: _versionRe);
    }
  }
  if (caps['db'] case final Map<String, Object?> db
      when db.containsKey('read') || db.containsKey('share')) {
    throw const BundleError(
      'not_shareable',
      'The bundle declares db.read or db.share, which are not shared',
    );
  }

  final filesJson = m['files'];
  if (filesJson is! Map<String, Object?>) throw _bad('files is not an object');
  if (filesJson.isEmpty || filesJson.length > maxBundleFiles) {
    throw _bad('files holds 0 or more than $maxBundleFiles entries');
  }
  final files = <String, ManifestFile>{};
  final folded = <String>{};
  var total = 0;
  for (final MapEntry(:key, :value) in filesJson.entries) {
    if (!isBundlePath(key)) {
      throw _bad('${jsonEncode(key)} is not a valid path');
    }
    if (!folded.add(key.toLowerCase())) {
      throw _bad('${jsonEncode(key)} repeats a path ignoring case');
    }
    final f = _object(value, 'files[$key]', const ['sha256', 'size', 'type']);
    final size = _int(f['size'], 'files[$key].size', 0, maxFileBytes);
    total += size;
    files[key] = ManifestFile(
      sha256: _string(f['sha256'], 'files[$key].sha256', re: _hashRe),
      size: size,
      type: _string(f['type'], 'files[$key].type', max: 100),
    );
  }
  if (!files.containsKey('index.html')) throw _bad('files has no index.html');
  if (icon.svg != null && !files.containsKey('icon.svg')) {
    throw _bad('icon names icon.svg but files has none');
  }
  if (total > maxFilesBytes) throw _bad('the files are over 64 MiB in all');

  ManifestSeed? seed;
  if (m['seed'] != null) {
    final s = _object(m['seed'], 'seed', const ['sha256', 'size', 'docs']);
    seed = ManifestSeed(
      sha256: _string(s['sha256'], 'seed.sha256', re: _hashRe),
      size: _int(s['size'], 'seed.size', 1, maxSeedBytes),
      docs: _int(s['docs'], 'seed.docs', 1, maxSeedDocs),
    );
  }

  final a = _object(m['author'], 'author', const ['key', 'name']);
  final author = ManifestAuthor(
    key: _string(a['key'], 'author.key', re: _keyRe),
    name: _shown(
      _stringOrNull(a['name'], 'author.name', min: 1, max: 64),
      'author.name',
    ),
  );

  ForkedFrom? forkedFrom;
  if (m['forked_from'] != null) {
    final f = _object(m['forked_from'], 'forked_from', const [
      'lineage', 'version', 'key', //
    ]);
    forkedFrom = ForkedFrom(
      lineage: _string(f['lineage'], 'forked_from.lineage', re: _lineageRe),
      version: _int(f['version'], 'forked_from.version', 1),
      key: _string(f['key'], 'forked_from.key', re: _keyRe),
    );
  }

  return Manifest._(
    _string(m['lineage'], 'lineage', re: _lineageRe),
    _int(m['version'], 'version', 1, 2147483647),
    _shown(_string(m['title'], 'title', min: 1, max: 200), 'title')!,
    icon,
    contract,
    caps,
    _stringOrNull(m['kit'], 'kit', re: _prefixedHashRe),
    Map.unmodifiable(files),
    _string(m['content_sha256'], 'content_sha256', re: _prefixedHashRe),
    seed,
    author,
    forkedFrom,
  );
}

/// The deepest nesting of objects and arrays a manifest's `capabilities`
/// or a seed document's `data` may have; the value itself is level 1.
const maxJsonDepth = 64;

/// Whether [v] nests objects and arrays at most [maxJsonDepth] deep.
bool withinJsonDepth(Object? v, [int depth = 1]) {
  if (v is Map) {
    if (depth > maxJsonDepth) return false;
    return v.values.every((e) => withinJsonDepth(e, depth + 1));
  }
  if (v is List) {
    if (depth > maxJsonDepth) return false;
    return v.every((e) => withinJsonDepth(e, depth + 1));
  }
  return true;
}

/// Whether [s] holds a character that would make a shown name or title
/// render as something else: a control character (C0, DEL, C1), a line
/// or paragraph separator, a bidirectional mark, embedding, override or
/// isolate, or an invisible zero-width space, word joiner or BOM.
/// Joiners used inside emoji and scripts (U+200C, U+200D) are allowed.
bool hasHiddenCharacters(String s) {
  for (final c in s.runes) {
    if (c < 0x20 ||
        (c >= 0x7f && c <= 0x9f) ||
        c == 0x061c ||
        c == 0x200b ||
        c == 0x200e ||
        c == 0x200f ||
        (c >= 0x2028 && c <= 0x202e) ||
        c == 0x2060 ||
        (c >= 0x2066 && c <= 0x2069) ||
        c == 0xfeff) {
      return true;
    }
  }
  return false;
}

String? _shown(String? v, String what) {
  if (v != null && hasHiddenCharacters(v)) {
    throw _bad('$what holds control or bidirectional characters');
  }
  return v;
}

/// A new lineage ID: `l_` and 16 random bytes in lower-case base32.
String newLineage([Random? random]) {
  final r = random ?? Random.secure();
  return 'l_${base32([for (var i = 0; i < 16; i++) r.nextInt(256)])}';
}

/// [bytes] in RFC 4648 base32 without padding, lower-case unless [upper].
String base32(List<int> bytes, {bool upper = false}) {
  const alphabet = 'abcdefghijklmnopqrstuvwxyz234567';
  final out = StringBuffer();
  var buffer = 0;
  var bits = 0;
  for (final v in bytes) {
    buffer = (buffer << 8) | v;
    bits += 8;
    while (bits >= 5) {
      bits -= 5;
      out.write(alphabet[(buffer >> bits) & 31]);
    }
    buffer &= (1 << bits) - 1;
  }
  if (bits > 0) out.write(alphabet[(buffer << (5 - bits)) & 31]);
  final s = out.toString();
  return upper ? s.toUpperCase() : s;
}
