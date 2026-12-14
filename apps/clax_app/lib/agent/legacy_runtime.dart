/// Moving an app written for the legacy runtime (`window.claude`, served
/// to a version whose `clax.json` names no root contract) to the one its
/// next version declares (`clax@1.0`, which has no `window.claude`).
///
/// Every new version declares a root contract, so the first change to
/// such an app takes it off `window.claude`: its `kit/` files are taken
/// from the kit Clax ships ([refreshedKit]), and a draft that still calls
/// the legacy runtime ([legacyRuntimeUses]) is refused at render and at
/// finish, before anything is published.
library;

import 'tools/draft.dart';
import 'tools/kit_tool.dart' show KitLoader, kitDir, kitParts;

/// A call into the legacy runtime: `window.claude`, `claude.use(` or
/// `claude.assetUrl`.
final _legacyCall = RegExp(
  r'window\.claude\b|\bclaude\.use\s*\(|\bclaude\.assetUrl\b',
);

/// At most this many places are named in [legacyRuntimeRefusal].
const _shownUses = 12;

/// Each `path:line` of [files] that calls the legacy runtime, in path
/// order.
List<String> legacyRuntimeUses(Map<String, String> files) => [
  for (final path in files.keys.toList()..sort())
    for (final (i, line) in files[path]!.split('\n').indexed)
      if (_legacyCall.hasMatch(line)) '$path:${i + 1}',
];

/// Why a draft whose files call the legacy runtime at [uses] is refused,
/// in words the agent can act on.
String legacyRuntimeRefusal(List<String> uses) {
  final shown = uses.take(_shownUses).join(', ');
  final more = uses.length > _shownUses
      ? ' and ${uses.length - _shownUses} more'
      : '';
  return 'This app was written for the legacy runtime; move these calls to '
      'window.clax: $shown$more. Its next version declares clax@1.0, which '
      'has no window.claude: use window.clax.<capability> '
      '(await clax.db.available, then clax.db.collection(…)) and '
      'clax.assetUrl(id).';
}

/// The start of the line the kit (`kit/kit.js` `getDb`) logs with
/// `console.error` when its page has no `db` capability.
const kitNoDb = '[kit] The db capability is not available';

/// Whether a page whose declaration is [capabilities] logged [consoleTexts]
/// saying the kit found no `db`: it then keeps its data in memory only,
/// so a render of a page that declares `db` fails on it.
bool kitLostDb(
  Iterable<String> consoleTexts,
  Map<String, Object?>? capabilities,
) =>
    (capabilities?.containsKey('db') ?? false) &&
    consoleTexts.any((t) => t.contains(kitNoDb));

/// What a render says when [kitLostDb].
const kitLostDbProblem =
    'the kit found no db capability (kit/kit.js getDb), so this page would '
    'keep its data in memory and lose it: reach db through window.clax.db '
    'and take kit/ from add_kit';

/// The kit files under `kit/` in [files] that differ from the kit Clax
/// ships, by path, with the shipped text, read through [load]. Files the
/// kit does not ship are left alone.
Future<Map<String, String>> refreshedKit(
  Map<String, String> files,
  KitLoader load,
) async {
  final shipped = {for (final names in kitParts.values) ...names};
  final out = <String, String>{};
  for (final name in shipped) {
    final path = '$kitDir/$name';
    final have = files[path];
    if (have == null) continue;
    final text = await load(name);
    if (text != have) out[path] = text;
  }
  return out;
}

/// Writes into [draft] the shipped kit ([refreshedKit]) over each of its
/// `kit/` files that differs: for a change to an app whose version names
/// no root contract, whose kit may reach `db` through `window.claude`.
/// Returns the paths written.
Future<List<String>> refreshLegacyKit(Draft draft, KitLoader load) async {
  final fresh = await refreshedKit(draft.files, load);
  for (final MapEntry(:key, :value) in fresh.entries) {
    draft.writeFile(key, value);
  }
  return [...fresh.keys];
}
