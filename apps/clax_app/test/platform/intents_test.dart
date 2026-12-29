import 'package:clax_app/platform/intents.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  final messenger =
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
  const channel = MethodChannel(ChannelIntents.channelName);

  Future<void> platformSays(MethodCall call) => messenger.handlePlatformMessage(
    ChannelIntents.channelName,
    const StandardMethodCodec().encodeMethodCall(call),
    (_) {},
  );

  group('ChannelIntents', () {
    late List<String> calls;
    late Object? initial;
    setUp(() {
      calls = [];
      initial = null;
      messenger.setMockMethodCallHandler(channel, (call) async {
        calls.add(call.method);
        return call.method == 'initial' ? initial : null;
      });
    });
    tearDown(() => messenger.setMockMethodCallHandler(channel, null));

    test('initial answers the intents run before Dart asked', () async {
      const aid = '7q3k9mzx2b4t';
      initial = ['comment', 'new', 'open:$aid', 7, ''];
      final intents = ChannelIntents();
      expect(await intents.initial(), ['comment', 'new', 'open:$aid']);
      expect(calls, ['initial']);
    });

    test('each intent run later arrives on the stream', () async {
      const aid = '7q3k9mzx2b4t';
      final intents = ChannelIntents();
      final got = <String>[];
      final sub = intents.intents.listen(got.add);
      await platformSays(const MethodCall('intent', 'comment'));
      await platformSays(const MethodCall('intent', 'new'));
      await platformSays(const MethodCall('intent', 'open:$aid'));
      await platformSays(const MethodCall('intent', 3));
      await platformSays(const MethodCall('other', 'comment'));
      await pumpEventQueue();
      expect(got, ['comment', 'new', 'open:$aid']);
      await sub.cancel();
    });

    test('without the platform half there are none', () async {
      messenger.setMockMethodCallHandler(channel, null);
      expect(await ChannelIntents().initial(), isEmpty);
    });
  });

  group('AppIntent.parse', () {
    const id = '7q3k9mzx2b4t';

    test('parses wire tokens, strict clax: shortcut URLs, and maps', () {
      expect(AppIntent.parse('comment'), const CommentAppIntent());
      expect(AppIntent.parse('new'), const NewAppIntent());
      expect(AppIntent.parse('open:$id'), const OpenAppIntent(id));
      expect(Intents.open(id), 'open:$id');
      expect(const CommentAppIntent().wire, 'comment');
      expect(const NewAppIntent().wire, 'new');
      expect(const OpenAppIntent(id).wire, 'open:$id');

      for (final raw in [
        'clax:open/$id',
        'clax://open/$id',
        'clax:open/$id/',
        'clax://open/$id/',
        'CLAX:open/$id',
        'Clax://open/$id/',
      ]) {
        expect(AppIntent.parse(raw), const OpenAppIntent(id), reason: raw);
      }

      for (final raw in ['clax:new', 'clax://new', 'clax:new/', 'CLAX://new']) {
        expect(AppIntent.parse(raw), const NewAppIntent(), reason: raw);
      }

      for (final raw in [
        'clax:comment',
        'clax://comment',
        'clax:comment/',
        'CLAX:comment/',
      ]) {
        expect(AppIntent.parse(raw), const CommentAppIntent(), reason: raw);
      }

      expect(
        AppIntent.parse({'action': 'open', 'artifact': id}),
        const OpenAppIntent(id),
      );
      expect(AppIntent.parse({'action': 'new'}), const NewAppIntent());
      expect(AppIntent.parse({'action': 'comment'}), const CommentAppIntent());
    });

    test('rejects unknown, malformed, query-bearing, and Get-in-Clax inputs', () {
      for (final raw in <Object?>[
        null,
        '',
        'unknown',
        'open:',
        'open:short',
        'open:7Q3K9MZX2B4T',
        'open:7q3k9mzx2b4i',
        'open:7q3k9mzx2b4l',
        'open:7q3k9mzx2b4o',
        'open:7q3k9mzx2b4u',
        'open:7q3k9mzx2b4t1',
        'open:../7q3k9mzx2b4t',
        'clax:get?url=${Uri.encodeQueryComponent('https://clax.dev/a/$id')}',
        'clax:open?url=${Uri.encodeQueryComponent('https://clax.dev/a/$id')}',
        'clax:new?prompt=evil',
        'clax:new?',
        'clax:new#frag',
        'clax:comment?x=1',
        'clax:open/$id?x=1',
        'clax:open/$id#top',
        'clax:open/$id/extra',
        'clax:open/$id//',
        'clax:///open/$id',
        'clax:/open/$id',
        'clax://user@open/$id',
        'clax://open:80/$id',
        'clax:open/7Q3K9MZX2B4T',
        'clax:open/7q3k9mzx2b4i',
        'clax:open/%37q3k9mzx2b4t',
        'https://clax.dev/a/$id',
        'https://clax.dev/a/$id/get',
        42,
        ['new'],
        {'action': 'open'},
        {'action': 'open', 'artifact': 'bad'},
        {'action': 'new', 'artifact': id},
        {'action': 'comment', 'artifact': id},
        {'action': 'other'},
      ]) {
        expect(AppIntent.parse(raw), isNull, reason: '$raw');
      }
    });

    test('FakeIntents.runIntent emits the wire token', () async {
      final intents = FakeIntents();
      final got = <String>[];
      final sub = intents.intents.listen(got.add);
      intents
        ..runIntent(const NewAppIntent())
        ..runIntent(const OpenAppIntent(id))
        ..runIntent(const CommentAppIntent());
      await pumpEventQueue();
      expect(got, ['new', 'open:$id', 'comment']);
      await sub.cancel();
    });
  });
}
