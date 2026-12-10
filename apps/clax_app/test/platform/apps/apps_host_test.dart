import 'dart:async';
import 'dart:typed_data';

import 'package:clax_app/clax/api.dart';
import 'package:clax_app/clax/fake_api.dart';
import 'package:clax_app/platform/apps/apps_host.dart';
import 'package:clax_app/ui/host_protocol.dart';
import 'package:flutter_test/flutter_test.dart';

import '../../support/fake_clock.dart';

class _ScriptedPrompter implements AppsConsentPrompter {
  AppsConsentChoice listAnswer = AppsConsentChoice.allowAlways;
  AppsConsentChoice editAnswer = AppsConsentChoice.allowAlways;
  AppsConsentChoice requestAnswer = AppsConsentChoice.allowOnce;

  Future<AppsConsentChoice> Function()? onAskList;
  Future<AppsConsentChoice> Function()? onAskEdit;
  Future<AppsConsentChoice> Function()? onAskRequest;

  final List<String> listCalls = [];
  final List<
    ({
      String callerTitle,
      String targetTitle,
      EditConsentAction action,
      List<String> extraCapabilities,
    })
  >
  editCalls = [];
  final List<
    ({
      String callerTitle,
      String targetTitle,
      String prompt,
      List<String> extraCapabilities,
    })
  >
  requestCalls = [];

  @override
  Future<AppsConsentChoice> askList({required String callerTitle}) async {
    listCalls.add(callerTitle);
    if (onAskList != null) return onAskList!();
    return listAnswer;
  }

  @override
  Future<AppsConsentChoice> askEdit({
    required String callerTitle,
    required String targetTitle,
    required EditConsentAction action,
    required List<String> extraCapabilities,
  }) async {
    editCalls.add((
      callerTitle: callerTitle,
      targetTitle: targetTitle,
      action: action,
      extraCapabilities: extraCapabilities,
    ));
    if (onAskEdit != null) return onAskEdit!();
    return editAnswer;
  }

  @override
  Future<AppsConsentChoice> askRequest({
    required String callerTitle,
    required String targetTitle,
    required String prompt,
    required List<String> extraCapabilities,
  }) async {
    requestCalls.add((
      callerTitle: callerTitle,
      targetTitle: targetTitle,
      prompt: prompt,
      extraCapabilities: extraCapabilities,
    ));
    if (onAskRequest != null) return onAskRequest!();
    return requestAnswer;
  }
}

void main() {
  late FakeClaxApi api;
  late FakeClock clock;
  late AppsGrantStore grants;
  late _ScriptedPrompter prompter;
  late Set<String> homeIds;
  late Set<String> updatingIds;
  late Set<String> changingIds;
  late bool agentReady;
  late List<String> heldIds;
  late List<(String, String)> sentThreads;
  late AppsHost host;

  setUp(() {
    api = FakeClaxApi();
    clock = FakeClock();
    grants = AppsGrantStore.memory(clock: clock);
    prompter = _ScriptedPrompter();
    homeIds = <String>{};
    updatingIds = <String>{};
    changingIds = <String>{};
    agentReady = true;
    heldIds = <String>[];
    sentThreads = <(String, String)>[];
    host = AppsHost(
      api: api,
      grants: grants,
      isHome: homeIds.contains,
      isUpdating: updatingIds.contains,
      isChanging: changingIds.contains,
      hold: <T>(aid, run) async {
        heldIds.add(aid);
        return run();
      },
      canRequestAgent: () => agentReady,
      prompt: prompter,
      onThreadSent: (aid, tid) => sentThreads.add((aid, tid)),
      clock: clock,
    );
  });

  tearDown(() {
    host.dispose();
    grants.dispose();
  });

  group('apps.list', () {
    test(
      'prompts once, excludes home app and drafts, sets self, omits docs/caps, and gates live events',
      () async {
        final caller = api.seedArtifact(
          'Theme Editor',
          {'index.html': '<h1>Editor</h1>'},
          description: 'Edits themes',
          capabilities: {'apps': {}, 'edit_apps': {}},
          icon: '🎨',
        );
        final target = api.seedArtifact(
          'Timer',
          {'index.html': '<h1>Timer</h1>'},
          description: 'Pomodoro timer',
          capabilities: {'db': {}, 'net': {'hosts': ['api.example.com']}},
          icon: 'clock',
        );
        final home = api.seedArtifact('Home', {'index.html': '<h1>Home</h1>'});
        homeIds.add(home);
        await api.createDraft(
          of: target,
          title: 'Timer draft',
          files: {'index.html': '<h1>Draft</h1>'},
        );

        expect(host.mayPushList(caller), isFalse);

        final res = await host.handle(
          caller,
          const DeviceRequest(id: 'r1', cap: 'apps', method: 'list', args: []),
        );
        expect(res.code, isNull);
        expect(prompter.listCalls, ['Theme Editor']);
        expect(host.mayPushList(caller), isTrue);

        final items = (res.value as List<Object?>)
            .cast<Map<String, Object?>>();
        expect(items.map((e) => e['id']), unorderedEquals([caller, target]));

        final selfItem = items.singleWhere((e) => e['id'] == caller);
        final otherItem = items.singleWhere((e) => e['id'] == target);
        expect(selfItem['self'], isTrue);
        expect(otherItem['self'], isFalse);
        expect(otherItem['title'], 'Timer');
        expect(otherItem['description'], 'Pomodoro timer');
        expect(otherItem['version'], 1);
        expect(otherItem['icon'], {'word': 'clock'});
        expect(otherItem.containsKey('capabilities'), isFalse);
        expect(otherItem.containsKey('documents'), isFalse);

        // Second call uses stored grant without prompting again.
        final res2 = await host.handle(
          caller,
          const DeviceRequest(id: 'r2', cap: 'apps', method: 'list', args: []),
        );
        expect(res2.code, isNull);
        expect(prompter.listCalls, hasLength(1));

        // Broadcast events personalize `self` via forCaller.
        final pushed = <List<Map<String, Object?>>>[];
        final sub = host.listEvents.listen(pushed.add);
        addTearDown(sub.cancel);
        await host.notifyAppsChanged();
        expect(pushed, hasLength(1));
        final personalized = host.forCaller(caller, pushed.single);
        expect(
          personalized.singleWhere((e) => e['id'] == caller)['self'],
          isTrue,
        );
        expect(
          personalized.singleWhere((e) => e['id'] == target)['self'],
          isFalse,
        );
      },
    );

    test('deny remembers refusal; dismiss stores nothing and re-prompts', () async {
      final caller = api.seedArtifact('Caller', {'index.html': '<h1>C</h1>'});

      prompter.listAnswer = AppsConsentChoice.dismissed;
      final d = await host.handle(
        caller,
        const DeviceRequest(id: 'r1', cap: 'apps', method: 'list', args: []),
      );
      expect(d.code, 'refused');
      expect(grants.listGrant(caller), isNull);

      prompter.listAnswer = AppsConsentChoice.deny;
      final denied = await host.handle(
        caller,
        const DeviceRequest(id: 'r2', cap: 'apps', method: 'list', args: []),
      );
      expect(denied.code, 'refused');
      expect(grants.listGrant(caller)?.allowed, isFalse);
      expect(prompter.listCalls, hasLength(2));

      // Subsequent call does not re-prompt once denied.
      final deniedAgain = await host.handle(
        caller,
        const DeviceRequest(id: 'r3', cap: 'apps', method: 'list', args: []),
      );
      expect(deniedAgain.code, 'refused');
      expect(prompter.listCalls, hasLength(2));
      expect(host.mayPushList(caller), isFalse);
    });
  });

  group('edit_apps.read', () {
    test('rejects invalid ID, self, home app, draft, missing, and live page', () async {
      final caller = api.seedArtifact('Editor', {'index.html': '<h1>E</h1>'});
      final home = api.seedArtifact('Home', {'index.html': '<h1>H</h1>'});
      homeIds.add(home);
      final live = api.seedArtifact(
        'Live Doc',
        {'index.html': '<h1>L</h1>'},
        kind: 'live',
      );
      final target = api.seedArtifact('Target', {'index.html': '<h1>T</h1>'});
      final draft = await api.createDraft(
        of: target,
        title: 'Target draft',
        files: {'index.html': '<h1>D</h1>'},
      );

      Future<DeviceResult> read(String id) => host.handle(
        caller,
        DeviceRequest(id: 'q', cap: 'edit_apps', method: 'read', args: [id]),
      );

      expect((await read('not-valid')).code, 'bad_request');
      expect((await read(caller)).code, 'refused');
      expect((await read(home)).code, 'refused');
      expect((await read(live)).code, 'refused');
      expect((await read(draft.id)).code, 'not_found');
      expect((await read('zzzzzzzzzzzz')).code, 'not_found');
      expect(prompter.editCalls, isEmpty);
    });

    test(
      'strips clax.json, reports privilege mismatch, and honours allowOnce vs allowAlways vs deny',
      () async {
        final caller = api.seedArtifact(
          'Theme Editor',
          {'index.html': '<h1>E</h1>'},
          capabilities: {
            'edit_apps': {},
            'net': {
              'hosts': ['a.example.com'],
            },
          },
        );
        final target = api.seedArtifact(
          'Camera App',
          {
            'index.html': '<h1>Cam</h1>',
            'style.css': 'body { color: red; }',
            'clax.json': '{"capabilities":{"camera":{}}}',
          },
          entries: {
            'logo.png': FileEntry.bytes(
              Uint8List.fromList([0x89, 0x50, 0x4e, 0x47]),
              type: 'image/png',
            ),
          },
          capabilities: {
            'camera': {},
            'net': {
              'hosts': ['a.example.com', 'b.example.com'],
            },
          },
        );

        prompter.editAnswer = AppsConsentChoice.allowOnce;
        final r1 = await host.handle(
          caller,
          DeviceRequest(id: 'r1', cap: 'edit_apps', method: 'read', args: [target]),
        );
        expect(r1.code, isNull);
        expect(prompter.editCalls, hasLength(1));
        expect(prompter.editCalls.single.action, isA<EditReadAction>());
        expect(
          prompter.editCalls.single.extraCapabilities,
          ['net', 'camera'],
        );
        expect(grants.editGrant(caller, target), isNull);

        final data = r1.value as Map<String, Object?>;
        final files = (data['files'] as Map<Object?, Object?>)
            .cast<String, String>();
        expect(files.keys, unorderedEquals(['index.html', 'style.css']));
        expect(files.containsKey('clax.json'), isFalse);
        expect(data['otherFiles'], ['logo.png']);

        // allowOnce re-prompts on next call; now grant allowAlways.
        prompter.editAnswer = AppsConsentChoice.allowAlways;
        final r2 = await host.handle(
          caller,
          DeviceRequest(id: 'r2', cap: 'edit_apps', method: 'read', args: [target]),
        );
        expect(r2.code, isNull);
        expect(prompter.editCalls, hasLength(2));
        expect(grants.editGrant(caller, target)?.allowed, isTrue);

        // Standing allowAlways does not re-prompt.
        final r3 = await host.handle(
          caller,
          DeviceRequest(id: 'r3', cap: 'edit_apps', method: 'read', args: [target]),
        );
        expect(r3.code, isNull);
        expect(prompter.editCalls, hasLength(2));
      },
    );
  });

  group('edit_apps.publish', () {
    test(
      'rejects clax.json, deleting index.html, bad paths, oversized files, and bad icon.svg',
      () async {
        final caller = api.seedArtifact('Editor', {'index.html': '<h1>E</h1>'});
        final target = api.seedArtifact('Target', {'index.html': '<h1>T</h1>'});
        await grants.setEditGrant(caller, target, allowed: true);

        Future<DeviceResult> pub(Map<String, Object?> opts) => host.handle(
          caller,
          DeviceRequest(
            id: 'p',
            cap: 'edit_apps',
            method: 'publish',
            args: [target, opts],
          ),
        );

        expect(
          (await pub({
            'ifVersion': 1,
            'files': {'CLAX.JSON': '{"capabilities":{"net":{}}}'},
          })).code,
          'refused',
        );
        expect(
          (await pub({
            'ifVersion': 1,
            'files': {'index.html': null},
          })).code,
          'bad_request',
        );
        expect(
          (await pub({
            'ifVersion': 1,
            'files': {'../escape.js': 'alert(1)'},
          })).code,
          'bad_request',
        );
        expect(
          (await pub({
            'ifVersion': 1,
            'files': {'big.txt': 'a' * (AppsHost.maxFileBytes + 1)},
          })).code,
          'bad_request',
        );
        expect(
          (await pub({
            'ifVersion': 1,
            'files': {'icon.svg': '<svg><script>alert(1)</script></svg>'},
          })).code,
          'bad_request',
        );
      },
    );

    test(
      'carries forward untouched index.html and binary assets, preserves capabilities, runs inside hold, and stamps attribution',
      () async {
        final caller = api.seedArtifact('Theme Studio', {'index.html': '<h1>S</h1>'});
        final png = Uint8List.fromList([0x89, 0x50, 0x4e, 0x47, 1, 2, 3]);
        final target = api.seedArtifact(
          'Timer',
          {
            'index.html': '<h1>Timer</h1>',
            'style.css': 'body { color: black; }',
            'old.js': 'console.log(1);',
          },
          entries: {'badge.png': FileEntry.bytes(png, type: 'image/png')},
          capabilities: {'notify': {}},
        );

        final res = await host.handle(
          caller,
          DeviceRequest(
            id: 'p1',
            cap: 'edit_apps',
            method: 'publish',
            args: [
              target,
              {
                'ifVersion': 1,
                'title': 'Timer Pro',
                'description': 'Styled timer',
                'label': 'Dark theme',
                'note': 'Updated palette',
                'files': {
                  'style.css': 'body { color: white; }',
                  'old.js': null,
                },
              },
            ],
          ),
        );

        expect(res.code, isNull);
        expect(res.value, {'id': target, 'version': 2});
        expect(heldIds, [target]);
        expect(prompter.editCalls, hasLength(1));
        expect(
          (prompter.editCalls.single.action as EditPublishAction).paths,
          ['old.js', 'style.css'],
        );

        // Verify by_page flag, non-escalated capabilities, attribution, and carry-forward.
        expect(api.byPageVersions, contains((target, 2)));
        final detail = await api.getArtifact(target);
        expect(detail.artifact.title, 'Timer Pro');
        expect(detail.artifact.description, 'Styled timer');
        expect(detail.artifact.capabilities, {'notify': {}});
        expect(detail.versions.last.label, contains('Theme Studio'));
        expect(detail.versions.last.note, contains('Theme Studio'));
        expect(await api.readFile(target, 2, 'index.html'), '<h1>Timer</h1>');
        expect(
          await api.readFile(target, 2, 'style.css'),
          'body { color: white; }',
        );
        expect(await api.readFileBytes(target, 2, 'badge.png'), png);
        expect(detail.versions.last.files.containsKey('old.js'), isFalse);
      },
    );

    test('returns conflict with current version on stale ifVersion, and busy while changing/updating', () async {
      final caller = api.seedArtifact('Editor', {'index.html': '<h1>E</h1>'});
      final target = api.seedArtifact('Target', {'index.html': '<h1>v1</h1>'});
      await grants.setEditGrant(caller, target, allowed: true);
      await api.publish(
        target,
        PublishRequest(ifVersion: 1, files: const {'index.html': '<h1>v2</h1>'}),
      );

      final conflict = await host.handle(
        caller,
        DeviceRequest(
          id: 'c1',
          cap: 'edit_apps',
          method: 'publish',
          args: [
            target,
            {
              'ifVersion': 1,
              'files': {'index.html': '<h1>stale</h1>'},
            },
          ],
        ),
      );
      expect(conflict.code, 'conflict');
      expect(conflict.extra, {'current': 2});

      updatingIds.add(target);
      final busy1 = await host.handle(
        caller,
        DeviceRequest(
          id: 'b1',
          cap: 'edit_apps',
          method: 'publish',
          args: [
            target,
            {
              'ifVersion': 2,
              'files': {'index.html': '<h1>v3</h1>'},
            },
          ],
        ),
      );
      expect(busy1.code, 'busy');
      updatingIds.clear();

      changingIds.add(target);
      final busy2 = await host.handle(
        caller,
        DeviceRequest(
          id: 'b2',
          cap: 'edit_apps',
          method: 'publish',
          args: [
            target,
            {
              'ifVersion': 2,
              'files': {'index.html': '<h1>v3</h1>'},
            },
          ],
        ),
      );
      expect(busy2.code, 'busy');
    });
  });

  group('edit_apps.request', () {
    test(
      'rejects invalid/bidi prompts, returns unavailable without agent, and ALWAYS prompts even with standing edit grant',
      () async {
        final caller = api.seedArtifact('Helper', {'index.html': '<h1>H</h1>'});
        final target = api.seedArtifact(
          'Budget',
          {'index.html': '<h1>B</h1>'},
          capabilities: {'net': {'hosts': ['bank.example']}},
        );
        await grants.setEditGrant(caller, target, allowed: true);

        // Bidi override rejected.
        final bidi = await host.handle(
          caller,
          DeviceRequest(
            id: 'r1',
            cap: 'edit_apps',
            method: 'request',
            args: [
              target,
              {'prompt': 'Add \u202e spoofing'},
            ],
          ),
        );
        expect(bidi.code, 'bad_request');

        // Unavailable when no agent is configured.
        agentReady = false;
        final unavail = await host.handle(
          caller,
          DeviceRequest(
            id: 'r2',
            cap: 'edit_apps',
            method: 'request',
            args: [
              target,
              {'prompt': 'Add CSV export'},
            ],
          ),
        );
        expect(unavail.code, 'unavailable');
        agentReady = true;

        // Always prompts even though caller already holds standing allowAlways.
        final ok = await host.handle(
          caller,
          DeviceRequest(
            id: 'r3',
            cap: 'edit_apps',
            method: 'request',
            args: [
              target,
              {'prompt': 'Add CSV export'},
            ],
          ),
        );
        expect(ok.code, isNull);
        expect(prompter.requestCalls, hasLength(1));
        expect(prompter.requestCalls.single.prompt, 'Add CSV export');
        expect(prompter.requestCalls.single.extraCapabilities, ['net']);

        final out = ok.value as Map<String, Object?>;
        expect(out['id'], target);
        expect(out['queued'], isTrue);
        final tid = out['threadId'] as String;
        expect(sentThreads, [(target, tid)]);
        expect(
          api.calls.where((c) => c.name == 'createThread'),
          hasLength(1),
        );
        expect(
          api.calls.where((c) => c.name == 'sendThread'),
          hasLength(1),
        );
      },
    );
  });

  group('concurrency', () {
    test('overlapping consent prompts serialize strictly', () async {
      final caller1 = api.seedArtifact('App One', {'index.html': '<h1>1</h1>'});
      final caller2 = api.seedArtifact('App Two', {'index.html': '<h1>2</h1>'});

      final firstStarted = Completer<void>();
      final releaseFirst = Completer<AppsConsentChoice>();
      var active = 0;
      var maxConcurrent = 0;

      prompter.onAskList = () async {
        active++;
        if (active > maxConcurrent) maxConcurrent = active;
        if (!firstStarted.isCompleted) {
          firstStarted.complete();
          final ans = await releaseFirst.future;
          active--;
          return ans;
        }
        active--;
        return AppsConsentChoice.allowAlways;
      };

      final f1 = host.handle(
        caller1,
        const DeviceRequest(id: '1', cap: 'apps', method: 'list', args: []),
      );
      await firstStarted.future;
      final f2 = host.handle(
        caller2,
        const DeviceRequest(id: '2', cap: 'apps', method: 'list', args: []),
      );

      // Second prompt has not started while first is open.
      await nextTurn();
      expect(prompter.listCalls, ['App One']);

      releaseFirst.complete(AppsConsentChoice.allowAlways);
      final results = await Future.wait([f1, f2]);
      expect(results[0].code, isNull);
      expect(results[1].code, isNull);
      expect(maxConcurrent, 1);
      expect(prompter.listCalls, ['App One', 'App Two']);
    });
  });
}
