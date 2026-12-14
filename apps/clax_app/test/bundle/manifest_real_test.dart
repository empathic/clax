import 'dart:convert';
import 'dart:io';
import 'dart:math';

import 'package:clax_app/bundle/bundle_reader.dart';
import 'package:clax_app/bundle/doc_snapshot.dart';
import 'package:clax_app/bundle/exporter.dart';
import 'package:clax_app/bundle/installer.dart';
import 'package:clax_app/bundle/lineage_store.dart';
import 'package:clax_app/bundle/updater.dart';
import 'package:clax_app/clax/api.dart';
import 'package:clax_app/clax/http_api.dart';
import 'package:clax_app/platform/bundle_key.dart';
import 'package:flutter_test/flutter_test.dart';

import '../support/fake_inspector.dart';
import '../support/paths.dart';
import '../support/real_core.dart';

/// An app that reads another app (`db.read`) exported, installed into a
/// second home and updated there, over two real embedded cores. The
/// daemon writes each version's `clax.json` from its declaration, and that
/// file names the other app: a bundle carries none, and the installer and
/// updater pass the bundle's declaration as `capabilities`, so the daemon
/// writes the file again on the other home.
void main() {
  test(
    'an app declaring db.read exports, installs and updates, its bundle holding no clax.json',
    () async {
      final a = await _Home.open('A', seed: 1);
      final b = await _Home.open('B', seed: 2);

      final runs = await a.api.createArtifact(
        PublishRequest(
          contract: appContract,
          title: 'Runs',
          capabilities: {'db': <String, Object?>{}},
          files: {'index.html': '<p>runs</p>'},
        ),
      );
      final created = await a.api.createArtifact(
        PublishRequest(
          contract: appContract,
          title: 'Dashboard',
          capabilities: {
            'db': {
              'read': [runs.artifact.id],
            },
          },
          files: {'index.html': '<p>one</p>'},
        ),
      );
      final aid = created.artifact.id;
      expect(created.version.files.keys, contains('clax.json'));

      final first = await a.exporter.export(aid);
      final v1 = await BundleReader.read(first.bytes);
      expect(v1.files.keys, isNot(contains('clax.json')));
      expect(v1.manifest.capabilities, {'db': <String, Object?>{}});
      expect(v1.manifest.contract, 'clax@1.0');

      final mine = (await b.installer.install(
        await b.installer.open(first.bytes),
      )).aid;
      final installed = await b.api.getArtifact(mine);
      expect(installed.artifact.capabilities, {'db': <String, Object?>{}});
      expect(installed.artifact.contract, 'clax@1.0');
      expect(installed.current?.files.keys, contains('clax.json'));
      expect(installed.current?.contentSha256, v1.manifest.contentSha256);

      await a.api.publish(
        aid,
        PublishRequest(ifVersion: 1, files: {'index.html': '<p>two</p>'}),
      );
      final second = await a.exporter.export(aid);
      final v2 = await BundleReader.read(second.bytes);
      expect(v2.files.keys, isNot(contains('clax.json')));

      final out = await b.updater.update(mine, v2);
      expect(out, isA<UpdateLanded>(), reason: '$out');
      final updated = await b.api.getArtifact(mine);
      expect(updated.artifact.currentVersion, 2);
      expect(updated.artifact.capabilities, {'db': <String, Object?>{}});
      expect(updated.artifact.contract, 'clax@1.0');
      expect(
        await b.api.readFiles(mine, 2),
        containsPair('index.html', '<p>two</p>'),
      );
    },
    skip: RealCore.skip,
    timeout: const Timeout(Duration(minutes: 3)),
  );
  _appsDeclare();
}

/// The core gives a write that names no root contract one, as it does for
/// every writer: a new artifact is `clax@1.0`, and a publish that removes
/// `clax.json` keeps the page's root, written into the version's file. A
/// draft declares its own, and the shipped home bundle installs as a page
/// served under `clax@1.0`, without the claude.ai polyfill.
void _appsDeclare() => test(
  'an app session that names no root contract is given one, and the home app '
  'installs served under clax@1.0',
  () async {
    final a = await _Home.open('C', seed: 3);
    final plain = await a.api.createArtifact(
      PublishRequest(title: 'Old', files: {'index.html': '<p>1</p>'}),
    );
    expect(plain.artifact.contract, 'clax@1.0');
    final made = await a.api.createArtifact(
      PublishRequest(
        title: 'Runs',
        contract: appContract,
        files: {'index.html': '<p>1</p>'},
      ),
    );
    final aid = made.artifact.id;
    expect(made.artifact.contract, 'clax@1.0');
    final draft = await a.api.createDraft(
      of: aid,
      title: 'Runs',
      contract: appContract,
      files: {'index.html': '<p>d</p>'},
    );
    expect(draft.version, 1);
    await a.api.publish(
      aid,
      PublishRequest(
        ifVersion: 1,
        files: {'index.html': '<p>2</p>', 'clax.json': null},
      ),
    );
    final kept = await a.api.getArtifact(aid);
    expect(kept.artifact.currentVersion, 2);
    expect(kept.artifact.contract, 'clax@1.0');
    expect(
      jsonDecode((await a.api.readFile(aid, 2, 'clax.json'))!),
      containsPair('contract', 'clax@1.0'),
    );

    final home = File(appPath('assets/home/home.clax')).readAsBytesSync();
    final installed = await a.installer.install(await a.installer.open(home));
    final d = await a.api.getArtifact(installed.aid);
    expect(d.artifact.contract, 'clax@1.0');
    final page = await a.api.readFile(installed.aid, 1, 'clax.json');
    expect(jsonDecode(page!), containsPair('contract', 'clax@1.0'));
  },
  skip: RealCore.skip,
  timeout: const Timeout(Duration(minutes: 3)),
);

/// One app home over a real core: its API, lineage store, install key and
/// the bundle services the app runs.
class _Home {
  _Home._(this.api, this.exporter, this.installer, this.updater);

  final HttpClaxApi api;
  final Exporter exporter;
  final Installer installer;
  final Updater updater;

  static Future<_Home> open(String name, {required int seed}) async {
    final core = await RealCore.open();
    final api = core.api();
    await api.registerAppSession(
      installId: 'install-$name',
      pid: pid,
      cwd: core.dir.path,
    );
    final support = Directory('${core.dir.path}/support');
    final store = LineageStore(support);
    final key = BundleKey(_Seed(), random: Random(seed));
    return _Home._(
      api,
      Exporter(api: api, store: store, key: key, random: Random(seed)),
      Installer(api: api, store: store, key: key),
      Updater(
        api: api,
        store: store,
        inspector: FakeInspector(),
        baseUrl: () => core.shell,
        snapshots: DocSnapshots(api, support),
        busy: (_) => false,
      ),
    );
  }
}

/// A [BundleSeedStorage] in memory.
class _Seed implements BundleSeedStorage {
  String? seed;

  @override
  Future<String?> read() async => seed;

  @override
  Future<void> write(String s) async => seed = s;
}
