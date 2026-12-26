import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';

import '../agent/failure.dart';
import '../agent/plan.dart' show Plan;
import '../agent/worker.dart' show BuildState;
import '../clax/api.dart';
import '../platform/voice.dart';
import 'approval_sheet.dart';
import 'build_plan.dart'
    show BuildLink, buildGoing, buildHeadline, planCount, showBuildSheet;
import 'developer.dart';
import 'kit/kit.dart';
import 'layout.dart';
import 'theme.dart';
import 'tokens.g.dart';
import 'user_message.dart';

/// Where a thread stands, as the thread page shows it.
enum ThreadStatus {
  /// Open and never sent to the agent: only the owner sees it.
  unsent,

  /// Sent; the agent has not taken it yet.
  sent,

  /// The agent took it and has not answered the last comment.
  working,

  /// The agent answered the last comment.
  replied,

  /// The agent's last comment is this app's failure reply
  /// ([isAppFailureReply]).
  failed,

  /// Resolved.
  resolved,
}

/// [t]'s status. An agent that took a sent thread acknowledges its
/// feedback (the app's session acknowledges when its poll takes it), so a
/// thread whose last comment is the person's reads `working` once its
/// feedback is `acknowledged`.
ThreadStatus threadStatus(ThreadView t) {
  if (!t.isOpen) return ThreadStatus.resolved;
  if (!t.sentToAgent) return ThreadStatus.unsent;
  final last = t.comments.isEmpty ? null : t.comments.last;
  if (last != null && last.byAgent) {
    return isAppFailureReply(last) ? ThreadStatus.failed : ThreadStatus.replied;
  }
  return t.feedbackState?.state == 'acknowledged'
      ? ThreadStatus.working
      : ThreadStatus.sent;
}

/// The word for what an element is, by its ARIA role or tag, as the
/// bridge's names use them (`KIND_WORDS` in `web/bridge/src/protocol.ts`):
/// a name that is one of these words, or one of them "under ‘…’" a
/// heading, is the app's own words; any other name is the page's,
/// and is quoted.
const _kindOf = {
  'table': 'Table', 'grid': 'Table', 'canvas': 'Chart', 'svg': 'Chart', //
  'img': 'Image', 'image': 'Image', 'picture': 'Image', 'video': 'Video',
  'audio': 'Audio player', 'iframe': 'Embedded page', 'button': 'Button',
  'a': 'Link', 'link': 'Link', 'input': 'Field', 'textarea': 'Text box',
  'textbox': 'Text box', 'select': 'Menu', 'combobox': 'Menu',
  'checkbox': 'Checkbox', 'radio': 'Option', 'switch': 'Switch',
  'slider': 'Slider', 'heading': 'Heading', 'h1': 'Heading',
  'h2': 'Heading', 'h3': 'Heading', 'h4': 'Heading', 'h5': 'Heading',
  'h6': 'Heading', 'p': 'Paragraph', 'ul': 'List', 'ol': 'List',
  'list': 'List', 'li': 'List item', 'listitem': 'List item',
  'form': 'Form', 'figure': 'Figure', 'nav': 'Navigation',
  'navigation': 'Navigation', 'dialog': 'Dialog',
  'progress': 'Progress bar', 'progressbar': 'Progress bar',
  'blockquote': 'Quote', 'pre': 'Code block', 'code': 'Code',
};

final _kindWords = _kindOf.values.toSet();

/// The kind word for the last tag in [selector] (`main > h2.x` → "Heading").
String? _kindOfSelector(Object? selector) {
  if (selector is! String) return null;
  final last = selector.split(RegExp(r'[\s>+~]+')).where((p) => p.isNotEmpty);
  if (last.isEmpty) return null;
  final tag = RegExp(r'^[a-z][a-z0-9-]*', caseSensitive: false)
      .firstMatch(last.last)?[0]
      ?.toLowerCase();
  return tag == null ? null : _kindOf[tag];
}

/// [s] on one line, quote marks made ', cut at 60 characters with "…";
/// null when nothing is left.
String? _fenced(Object? s) {
  if (s is! String) return null;
  final t = s
      .replaceAll(RegExp(r'\s+'), ' ')
      .replaceAll(RegExp('["“”„‟«»‹›＂]'), "'")
      .trim();
  if (t.isEmpty) return null;
  final chars = t.runes.toList();
  return chars.length > 60
      ? '${String.fromCharCodes(chars.take(60)).trimRight()}…'
      : t;
}

/// What [anchor] is about, in a person's words, for a thread the shell
/// gave no label for, as the shell's own label reads (`anchorLabel` in
/// `web/shell/src/app/label.ts`): "Whole app"; the quoted text (the
/// anchor's spaced `label` when it has one); a custom anchor's name; the
/// name the bridge recorded at pick time, quoted when it is the page's
/// words ("“Save changes”") and not when it is a kind word ("Chart under
/// “p95”"); the kind word of its element's tag ("Table"); else "A spot
/// on the page". A drawn area reads "Area on …",
/// else "Area on the page". The shell's own label
/// (`ThreadSummary.label`) is preferred.
String anchorWords(Map<String, Object?> anchor) {
  final kind = anchor['kind'];
  if (kind == 'artifact') return 'Whole app';
  final quote = _fenced(anchor['label']) ?? _fenced(anchor['quote']);
  if (quote != null) return '“$quote”';
  if (kind == 'custom') {
    if (_fenced(anchor['custom_name']) case final n?) return '“$n”';
  }
  final area = kind == 'area';
  final name = anchor['name'];
  if (name is String && name.trim().isNotEmpty) {
    final t = name.trim();
    final under = RegExp(r'^(.+?) under ‘(.+)’$').firstMatch(t);
    final String what;
    if (under != null && _kindWords.contains(under[1])) {
      final heading = _fenced(under[2]);
      what = heading == null ? under[1]! : '${under[1]} under “$heading”';
    } else if (_kindWords.contains(t)) {
      what = t;
    } else {
      final own = _fenced(t);
      if (own != null) return area ? 'Area on “$own”' : '“$own”';
      what = '';
    }
    if (what.isNotEmpty) return area ? _areaOn(what) : what;
  }
  final area0 = anchor['area'];
  final tagged =
      _kindOf[area0 is Map ? area0['tag'] : null] ??
      _kindOfSelector(anchor['selector']);
  if (tagged != null) return area ? _areaOn(tagged) : tagged;
  return area ? 'Area on the page' : 'A spot on the page';
}

/// "Area on the …" with [what], a kind phrase ("Chart under “p95”"), in
/// lower case.
String _areaOn(String what) =>
    'Area on the ${what[0].toLowerCase()}${what.substring(1)}';

/// The thread page's subtitle: what [label] (the shell's label, or
/// [anchorWords]) is on, then version [n]: "Whole app · Version 1", "On
/// “Runs” · Version 3", "On the chart under “p95” · Version 3", "Area on
/// the page · Version 2". A phrase longer than 48 characters is cut, so
/// the version stays in a one-line subtitle.
String threadSubtitle(String label, int n) {
  final on = switch (label) {
    'Whole app' || 'A spot on the page' => label,
    _ when label.startsWith('Area on ') => label,
    _ when label.startsWith('“') => 'On $label',
    _ when _kindWords.any((w) => label == w || label.startsWith('$w ')) =>
      'On the ${label[0].toLowerCase()}${label.substring(1)}',
    _ => 'On $label',
  };
  // Long enough to say what it is, short enough that the version shows.
  final chars = on.runes.toList();
  if (chars.length <= 48) return '$on · Version $n';
  final cut = String.fromCharCodes(chars.take(46)).trimRight();
  // A quote cut open is closed again.
  final open = '“'.allMatches(cut).length > '”'.allMatches(cut).length;
  return '$cut…${open ? '”' : ''} · Version $n';
}

const _months = [
  'Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', //
  'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec',
];

/// [iso] relative to [now]: "just now", "5 min ago", "3 h ago", "2 d ago",
/// else the day ("12 Oct"); empty for a stamp it cannot read.
String relativeTime(String iso, DateTime now) {
  final t = DateTime.tryParse(iso);
  if (t == null) return '';
  final d = now.difference(t);
  if (d.inMinutes < 1) return 'just now';
  if (d.inMinutes < 60) return '${d.inMinutes} min ago';
  if (d.inHours < 24) return '${d.inHours} h ago';
  if (d.inDays < 7) return '${d.inDays} d ago';
  final l = t.toLocal();
  return '${l.day} ${_months[l.month - 1]}';
}

/// One thread of an app, whole: what it is anchored to, its clip, its
/// status, the versions that addressed it, and every comment (the
/// person's and the agent's, marked "Clax"), with a reply box.
///
/// - **Reply.** Send posts the text as the owner's comment
///   ([ClaxApi.postOwnerComment]); on a thread sent to the agent the
///   daemon sends it on. A failed post keeps the text and says why.
///   Focusing the box starts dictation when [autoDictate] is on, once per
///   focus; the mic starts and stops it. Heard words replace what
///   dictation added after the text the box held when it started.
/// - **Send to Clax** on a thread never sent ([ClaxApi.sendThread]).
/// - **Retry** when the agent's last comment is a failure reply and
///   [onRetry] is given: it calls [onRetry] with the thread's ID and posts
///   nothing. When [onRetry] answers that it queued the change, the page
///   reads the thread as working again until the thread changes; when it
///   queued nothing, the failure stays with a note saying so.
/// - **Authors.** Every comment the owner wrote reads "You", whatever name
///   it was posted with: the owner is known by public ID
///   ([ClaxApi.ownerPublicId], read once, and again after the first reply
///   while the owner did not exist). Other viewers keep their name, the
///   agent reads "Clax". A comment from the remote a linked app's public
///   copy is on ([ThreadComment.remoteOrigin]) carries that remote as a
///   source tag beside its author's name there ("Ada  clax.dev"). Each
///   comment is one screen-reader node, and a failure reply says
///   "failed".
/// - **Resolve** / **Reopen** as the owner.
/// - **Publish and reply.** While Claude's reply on a linked app's thread
///   waits for the version it tells of to be public ([heldReply]), the
///   page says so above the reply bar, with Publish vN and reply
///   ([publishAndReply]); a refusal is shown there.
/// - **Versions.** "Changed in vN" for each version that addressed the
///   thread calls [onPreview].
/// - **Landing.** Once the thread is first read, the page scrolls to
///   [focusComment] (or, with [focusLatestReply], to the newest comment
///   by Clax) and highlights it briefly; without either, or when it is not
///   there, it lands at the newest comment, at the bottom.
/// - **A run's threads.** With [run] of two or more thread IDs (the
///   threads one change answered, this one among them), a switcher reads
///   "‹ Run 1 of 3 ›", its arrows calling [onRun] with that thread.
/// - **Layout.** The bar is titled by the app's name ([appTitle], else
///   read from the daemon), with the anchor and the version under it
///   ([threadSubtitle]). The conversation and the reply bar keep to a
///   centred column at most [ClaxLayout.reading] wide.
///
/// The thread is read again on every `thread`, `comment`,
/// `thread_resolved`, `thread_deleted`, `feedback_state` and `version`
/// event of [aid], and on the event stream's `ready` and `resync`.
class ThreadDetail extends StatefulWidget {
  const ThreadDetail({
    super.key,
    required this.api,
    this.stream,
    required this.aid,
    required this.tid,
    required this.voice,
    required this.autoDictate,
    required this.onPreview,
    required this.onRetry,
    this.label,
    this.now = DateTime.now,
    this.focusComment,
    this.focusLatestReply = false,
    this.run = const [],
    this.onRun,
    this.waitingForConnection,
    this.onCancel,
    this.onTryNow,
    this.isStopped,
    this.appTitle,
    this.onOpenApp,
    this.leading,
    this.replies = true,
    this.heldReply,
    this.heldNote,
    this.publishAndReply,
    this.build,
    this.onViewPlan,
  });

  /// Live plans and build controls for this app; when the app has a plan,
  /// the page offers a Plan action in the bar and a plan banner above the
  /// comments.
  final BuildLink? build;

  /// Opens the app's plan; defaults to [showBuildSheet] using [build].
  final VoidCallback? onViewPlan;

  /// The version Claude's reply on this thread waits for (the reply is
  /// held until that version of a linked app is public), read with the
  /// thread; null, or an answer of null, when none waits.
  final Future<int?> Function()? heldReply;

  /// Publish vN and reply: publishes version `n` and posts the held reply,
  /// answering null once done, else why not in a sentence. With
  /// [heldReply], the page offers it while a reply waits.
  final Future<String?> Function(int n)? publishAndReply;

  /// Why the publish of v`n`, which the held reply waits for, did not
  /// land (a publish left to go on that ended refused or moved), or null;
  /// shown on the held card.
  final Future<String?> Function(int n)? heldNote;

  /// Whether the page has its reply bar: false for a linked app whose
  /// public copy takes no comments, where a reply would be refused.
  final bool replies;

  /// The bar's leading control in place of the route's own Back: Back to
  /// a list the page is shown in the place of.
  final Widget? leading;

  /// Opens the app at this thread; null offers no Open app (the page is
  /// over the app already).
  final VoidCallback? onOpenApp;

  /// The app's name, for the title; null reads it from the daemon.
  final String? appTitle;

  /// The comment to land on and highlight.
  final String? focusComment;

  /// Whether to land on the newest comment by Clax when [focusComment] is
  /// null or not found.
  final bool focusLatestReply;

  /// The thread IDs of the change this thread came from, in order; the
  /// switcher shows for two or more.
  final List<String> run;

  /// Opens thread `tid` of [run] in this page's place.
  final ValueChanged<String>? onRun;

  /// How long a landed-on comment stays highlighted before it fades.
  static const glowFor = Duration(milliseconds: 1400);

  final ClaxApi api;

  /// The stream to follow the app's topic on, which the page leaves open;
  /// when null the page opens its own and closes it as it goes, so the
  /// topic lives as long as the page.
  final ClaxStream? stream;

  final String aid;
  final String tid;
  final VoiceInput voice;
  final bool autoDictate;

  /// Shows version `n` of the app.
  final void Function(int n) onPreview;

  /// Runs the thread's failed change again, answering whether it queued
  /// one; null when nothing can, and Retry is not offered.
  final Future<bool> Function(String tid)? onRetry;

  /// What the thread is anchored to in the shell's words; [anchorWords]
  /// of its anchor when null or empty.
  final String? label;

  /// The clock relative times are read against.
  final DateTime Function() now;

  /// The threads whose change waits for Claude, which cannot be reached:
  /// while it names this thread and the thread reads as sent or working,
  /// the status says "Waiting for Claude" (the change goes on by itself
  /// once Claude can be reached), with Try now ([onTryNow]) and Cancel
  /// ([onCancel]) when given.
  final ValueListenable<List<String>>? waitingForConnection;

  /// Stops this thread's part of the waiting change; the thread then reads
  /// as stopped ([isStopped]).
  final VoidCallback? onCancel;

  /// Tries the connection at once.
  final VoidCallback? onTryNow;

  /// Whether a thread was stopped (by Cancel, or the change's Stop) and
  /// waits to be sent again: a sent or working one then reads "Cancelled",
  /// with Send again ([onRetry]).
  final bool Function(String tid)? isStopped;

  @override
  State<ThreadDetail> createState() => _ThreadDetailState();
}

enum _Action { reply, send, resolve, reopen }

class _ThreadDetailState extends State<ThreadDetail> {
  ThreadView? _thread;
  var _gone = false;
  String? _loadError;
  Uint8List? _clip;
  var _clipAsked = false;

  ClaxStream? _stream;
  StreamSubscription<StreamEvent>? _events;
  var _loading = false;
  var _loadAgain = false;

  final _reply = TextEditingController();
  final _focus = FocusNode();
  _Action? _busy;
  String? _actionError;

  /// The comments whose Details are open.
  final _openDetails = <String>{};

  /// The comment count when Retry was tapped; the page reads the thread as
  /// working until the count moves on.
  int? _retriedAt;

  /// The owner's public ID, once read; null before the owner exists.
  String? _owner;

  /// The app's name, once read, when [ThreadDetail.appTitle] is null.
  String? _appTitle;

  /// The open approval request about this thread, while one waits: its
  /// author's comments are kept from Claude until the person decides.
  ApprovalRequest? _approval;

  /// The version Claude's held reply waits for, while one waits.
  int? _held;
  var _publishing = false;
  String? _publishError;

  // Build plan.
  Plan? _plan;
  BuildState? _buildState;
  StreamSubscription<Plan?>? _planSub;
  StreamSubscription<BuildState>? _buildSub;

  // Landing.
  final _scroll = ScrollController();
  var _landed = false;
  String? _highlighted;
  var _glow = false;
  Timer? _fade;

  // Dictation.
  StreamSubscription<VoiceResult>? _listen;
  var _listening = false;
  String? _voiceNote;

  /// The events of the app's topic that may change the thread, and the
  /// stream's own `resync` and `unsubscribed`, after which its events may
  /// have been missed.
  static const _eventTypes = {
    'thread',
    'comment',
    'thread_resolved',
    'thread_deleted',
    'feedback_state',
    'version',
    'resync',
    'unsubscribed',
  };

  @override
  void initState() {
    super.initState();
    _reply.addListener(() => setState(() {}));
    _focus.addListener(_onFocus);
    _watchBuild();
    unawaited(_follow());
    unawaited(_readOwner());
    if (widget.appTitle == null) unawaited(_readAppTitle());
  }

  @override
  void didUpdateWidget(ThreadDetail old) {
    super.didUpdateWidget(old);
    if (old.aid != widget.aid || old.build != widget.build) {
      _unwatchBuild();
      _plan = null;
      _buildState = null;
      _watchBuild();
    }
  }

  void _watchBuild() {
    final b = widget.build;
    if (b == null) return;
    final aid = widget.aid;
    _buildState = b.control.buildOf(aid);
    _planSub = b.plans.watch(aid).listen((p) {
      if (mounted) setState(() => _plan = p);
    });
    _buildSub = b.control.builds.where((s) => s.appId == aid).listen((s) {
      if (mounted) setState(() => _buildState = s);
    });
  }

  void _unwatchBuild() {
    unawaited(_planSub?.cancel());
    unawaited(_buildSub?.cancel());
    _planSub = null;
    _buildSub = null;
  }

  void _openPlan() {
    if (widget.onViewPlan case final open?) {
      open();
      return;
    }
    final b = widget.build;
    if (b == null) return;
    unawaited(
      showBuildSheet(
        context,
        b,
        widget.aid,
        side:
            ClaxFamily.of(context) == ClaxFamily.material &&
            ClaxWidth.of(context) >= ClaxWidth.medium,
      ),
    );
  }

  /// Subscribes the app's topic, then reads the thread, then reads it
  /// again on each of [_eventTypes].
  Future<void> _follow() async {
    final topic = 'artifact:${widget.aid}';
    final stream = _stream = widget.stream ?? widget.api.stream();
    _events = stream.events
        .where((e) => e.topic == topic && _eventTypes.contains(e.type))
        .listen((_) => unawaited(_load()), onError: (Object _) {});
    try {
      await stream.subscribe([topic]);
    } on Object {
      // The thread still reads; it only misses live changes until it is
      // opened again.
    }
    if (mounted) await _load();
  }

  Future<void> _readAppTitle() async {
    try {
      final app = await widget.api.getArtifact(widget.aid);
      if (mounted) setState(() => _appTitle = app.artifact.title);
    } on Object {
      // The title stays empty; the subtitle still says what this is.
    }
  }

  Future<void> _readOwner() async {
    try {
      final id = await widget.api.ownerPublicId();
      if (mounted && id != _owner) setState(() => _owner = id);
    } on ClaxApiError {
      // Owner comments then read by the name they were posted with.
    }
  }

  @override
  void dispose() {
    _unwatchBuild();
    unawaited(_events?.cancel());
    if (widget.stream == null) unawaited(_stream?.close());
    if (_listen != null) {
      unawaited(_listen!.cancel());
      unawaited(widget.voice.stop());
    }
    _reply.dispose();
    _focus.dispose();
    _scroll.dispose();
    _fade?.cancel();
    super.dispose();
  }

  // --- reading ---

  Future<void> _load() async {
    if (_loading) {
      _loadAgain = true;
      return;
    }
    _loading = true;
    try {
      do {
        _loadAgain = false;
        try {
          final all = await widget.api.threads(widget.aid);
          final t = all.where((t) => t.id == widget.tid).firstOrNull;
          if (!mounted) return;
          setState(() {
            _loadError = null;
            _gone = t == null;
            if (t != null) _show(t);
          });
        } on ClaxApiError catch (e) {
          if (!mounted) return;
          if (!e.isNotFound) logError('thread', e);
          setState(() {
            if (e.isNotFound) {
              _gone = true;
            } else {
              _loadError = 'Couldn’t read this thread. Try again.';
            }
          });
        }
      } while (_loadAgain);
    } finally {
      _loading = false;
    }
    _fetchClip();
    await _readHeld();
    await _readApproval();
  }

  /// Reads the open approval request about this thread from the inbox.
  Future<void> _readApproval() async {
    try {
      final page = await widget.api.inbox(kinds: const ['approval']);
      final r = page.items
          .map((i) => i.approval)
          .where((r) => r != null && r.isOpen && r.threadId == widget.tid)
          .firstOrNull;
      if (mounted && r?.id != _approval?.id) setState(() => _approval = r);
    } on Object catch (e) {
      logError('approval', e);
    }
  }

  Future<void> _review(ApprovalRequest r) async {
    await showApprovalSheet(
      context,
      api: widget.api,
      r: r,
      app: widget.appTitle ?? _appTitle,
    );
    if (mounted) await _readApproval();
  }

  /// "Clax keeps Bob’s comments from Claude until you allow them", with
  /// Review…, which opens the approval card.
  Widget _approvalLine(BuildContext context, ApprovalRequest r) {
    final theme = Theme.of(context);
    final p = claxPalette(context);
    return _column(
      Padding(
        key: const ValueKey('thread-approval'),
        padding: const EdgeInsets.fromLTRB(16, 8, 16, 8),
        child: SizedBox(
          width: double.infinity,
          child: Wrap(
            crossAxisAlignment: WrapCrossAlignment.center,
            spacing: 8,
            runSpacing: 4,
            children: [
              Text(
                'Clax keeps ${r.author.name}’s comments from Claude until '
                'you allow them.',
                style: theme.textTheme.bodyMedium?.copyWith(color: p.muted),
              ),
              ClaxButton(
                key: const ValueKey('thread-approval-review'),
                label: 'Review…',
                onPressed: () => unawaited(_review(r)),
              ),
            ],
          ),
        ),
      ),
    );
  }

  /// In the reply bar's place while the public copy takes no comments.
  Widget _commentsOff(BuildContext context) {
    final theme = Theme.of(context);
    final host = _thread?.linkedRemote ?? 'the public copy';
    return SafeArea(
      top: false,
      child: _column(
        Padding(
          key: const ValueKey('thread-comments-off'),
          padding: const EdgeInsets.fromLTRB(16, 8, 16, 12),
          child: SizedBox(
            width: double.infinity,
            child: Text(
              'Comments are off on $host. Turn them on in Share….',
              style: theme.textTheme.bodyMedium?.copyWith(
                color: claxPalette(context).muted,
              ),
            ),
          ),
        ),
      ),
    );
  }

  Future<void> _readHeld() async {
    final read = widget.heldReply;
    if (read == null) return;
    try {
      final n = await read();
      if (mounted && n != _held) setState(() => _held = n);
      final note = widget.heldNote;
      if (n == null || note == null || _publishing) return;
      final why = await note(n);
      if (mounted && why != null && !_publishing) {
        setState(() => _publishError = why);
      }
    } on Object catch (e) {
      logError('held reply', e);
    }
  }

  Future<void> _publishAndReply(int n) async {
    final go = widget.publishAndReply;
    if (go == null || _publishing) return;
    setState(() {
      _publishing = true;
      _publishError = null;
    });
    String? why;
    try {
      why = await go(n);
    } on Object catch (e) {
      why = userMessage(e);
    }
    if (!mounted) return;
    setState(() {
      _publishing = false;
      _publishError = why;
    });
    await _readHeld();
  }

  /// "Claude’s reply waits for vN to be public", with Publish vN and
  /// reply.
  Widget _heldCard(BuildContext context, int n) {
    final theme = Theme.of(context);
    final p = claxPalette(context);
    return Padding(
      key: const ValueKey('held-reply'),
      padding: const EdgeInsets.fromLTRB(16, 8, 16, 8),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        mainAxisSize: MainAxisSize.min,
        children: [
          Text(
            'Claude’s reply waits for v$n to be public.',
            style: theme.textTheme.bodyMedium?.copyWith(color: p.muted),
          ),
          if (_publishError case final why?)
            Padding(
              padding: const EdgeInsets.only(top: 4),
              child: Text(
                why,
                style: theme.textTheme.bodySmall?.copyWith(
                  color: theme.colorScheme.error,
                ),
              ),
            ),
          const SizedBox(height: 8),
          Align(
            alignment: AlignmentDirectional.centerStart,
            child: ClaxButton(
              key: const ValueKey('publish-and-reply'),
              kind: ClaxButtonKind.primary,
              label: 'Publish v$n and reply',
              onPressed: _publishing
                  ? null
                  : () => unawaited(_publishAndReply(n)),
            ),
          ),
        ],
      ),
    );
  }

  /// Shows [t]; inside setState.
  void _show(ThreadView t) {
    final retried = _retriedAt;
    if (retried != null && t.comments.length != retried) _retriedAt = null;
    _thread = t;
    // The first read lands at the newest comment; the focused one is lit
    // on the first read that holds it.
    final first = !_landed;
    _landed = true;
    final target = _wanted && _highlighted == null ? _target(t) : null;
    if (target != null) {
      _highlighted = target;
      _glow = true;
    }
    if (first || target != null) {
      WidgetsBinding.instance.addPostFrameCallback((_) => _land(target));
    }
  }

  /// Whether the page was asked to land on a comment.
  bool get _wanted => widget.focusComment != null || widget.focusLatestReply;

  /// The comment to land on in [t], if it holds it yet: [focusComment],
  /// else (with [focusLatestReply]) Clax's reply after the person's last
  /// comment, not an earlier one while the reply is not there yet.
  String? _target(ThreadView t) {
    final ids = {for (final c in t.comments) c.id};
    if (widget.focusComment case final id? when ids.contains(id)) return id;
    if (!widget.focusLatestReply) return null;
    final last = t.comments.lastOrNull;
    return last != null && last.byAgent ? last.id : null;
  }

  /// Scrolls to the newest comment, then to [target] and lights it.
  void _land(String? target) {
    if (!mounted) return;
    _toBottom();
    if (target == null) return;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted) return;
      final ctx = _commentKeys[target]?.currentContext;
      if (ctx != null) {
        unawaited(
          Scrollable.ensureVisible(
            ctx,
            alignment: 0.2,
            duration: const Duration(milliseconds: 250),
            curve: Curves.easeOutCubic,
          ),
        );
      }
      _fade?.cancel();
      _fade = Timer(ThreadDetail.glowFor, () {
        if (mounted) setState(() => _glow = false);
      });
    });
  }

  void _toBottom() {
    if (_scroll.hasClients) _scroll.jumpTo(_scroll.position.maxScrollExtent);
  }

  bool get _atBottom =>
      _scroll.hasClients &&
      _scroll.offset >= _scroll.position.maxScrollExtent - 1;

  final _commentKeys = <String, GlobalKey>{};

  void _fetchClip() {
    final t = _thread;
    if (t == null || !t.hasClip || _clipAsked) return;
    _clipAsked = true;
    unawaited(() async {
      try {
        final png = await widget.api.clip(widget.aid, widget.tid);
        if (!mounted || png == null) return;
        // The clip goes above the comments: a page at the newest comment
        // stays there.
        final bottom = _atBottom && _highlighted == null;
        setState(() => _clip = png);
        if (bottom) {
          WidgetsBinding.instance.addPostFrameCallback((_) => _toBottom());
        }
      } on ClaxApiError {
        // The page goes without its clip.
      }
    }());
  }

  // --- acting ---

  Future<void> _act(
    _Action a,
    Future<ThreadView> Function() call,
    String failed,
  ) async {
    if (_busy != null) return;
    setState(() {
      _busy = a;
      _actionError = null;
    });
    try {
      final t = await call();
      if (!mounted) return;
      setState(() {
        _show(t);
        if (a == _Action.reply) _reply.clear();
      });
    } on ClaxApiError catch (e) {
      logError('thread', e);
      if (mounted) setState(() => _actionError = '$failed. Try again.');
    } finally {
      if (mounted) setState(() => _busy = null);
    }
  }

  Future<void> _send() async {
    final text = _reply.text.trim();
    if (text.isEmpty) return;
    await _stopDictation();
    await _act(
      _Action.reply,
      () => widget.api.postOwnerComment(widget.aid, widget.tid, text),
      'Couldn’t send the reply',
    );
    // The first owner comment makes the owner.
    if (_owner == null) await _readOwner();
  }

  Future<void> _retry() async {
    final t = _thread;
    final retry = widget.onRetry;
    if (t == null || retry == null || _retriedAt != null) return;
    setState(() {
      _retriedAt = t.comments.length;
      _actionError = null;
    });
    final queued = await retry(widget.tid);
    if (!mounted || queued) return;
    setState(() {
      _retriedAt = null;
      _actionError = 'There was nothing to run again. Reply to ask once more.';
    });
  }

  // --- dictation ---

  void _onFocus() {
    if (_focus.hasFocus && widget.autoDictate && !_listening) {
      unawaited(_startDictation());
    }
  }

  Future<void> _toggleMic() =>
      _listening ? _stopDictation() : _startDictation();

  Future<void> _startDictation() async {
    if (_listening) return;
    setState(() {
      _listening = true;
      _voiceNote = null;
    });
    final available = await widget.voice.availability();
    if (!mounted) return;
    switch (available) {
      case VoiceDenied(:final reason) || VoiceUnsupported(:final reason):
        setState(() {
          _listening = false;
          _voiceNote = reason;
        });
        return;
      case VoiceAvailable():
    }
    final before = _reply.text.trim();
    _listen = widget.voice.listen().listen(
      (r) {
        if (!mounted) return;
        final text = before.isEmpty ? r.words : '$before ${r.words}';
        _reply.value = TextEditingValue(
          text: text,
          selection: TextSelection.collapsed(offset: text.length),
        );
      },
      onError: (Object e) {
        if (!mounted) return;
        if (e is VoiceError) logError('dictation', e);
        setState(
          () => _voiceNote = e is VoiceError
              ? e.message
              : 'Dictation stopped. ${logUserMessage('dictation', e)}',
        );
      },
      onDone: () {
        _listen = null;
        if (mounted) setState(() => _listening = false);
      },
    );
  }

  Future<void> _stopDictation() async {
    if (_listen == null) return;
    await widget.voice.stop();
  }

  // --- the view ---

  @override
  Widget build(BuildContext context) {
    final t = _thread;
    final label = t == null
        ? null
        : (widget.label?.isNotEmpty ?? false)
        ? widget.label!
        : anchorWords(t.anchor);
    return ClaxScaffold(
      title: widget.appTitle ?? _appTitle ?? '',
      subtitle: t == null ? null : threadSubtitle(label!, t.versionN),
      leading: widget.leading,
      actions: [
        if (_plan != null || widget.onViewPlan != null)
          widget.onOpenApp != null && ClaxWidth.of(context) < ClaxWidth.medium
              ? IconButton(
                  key: const ValueKey('thread-view-plan'),
                  tooltip: 'View plan',
                  onPressed: _openPlan,
                  icon: const Icon(Icons.checklist_rounded),
                )
              : TextButton(
                  key: const ValueKey('thread-view-plan'),
                  onPressed: _openPlan,
                  child: const Text('Plan'),
                ),
        if (widget.onOpenApp case final open?)
          TextButton(
            key: const ValueKey('thread-open-app'),
            onPressed: open,
            child: const Text('Open app'),
          ),
        if (t != null && t.isOpen)
          TextButton(
            key: const ValueKey('thread-resolve'),
            onPressed: _busy == null
                ? () => _act(
                    _Action.resolve,
                    () => widget.api.resolveAsOwner(widget.aid, widget.tid),
                    'Couldn’t resolve it',
                  )
                : null,
            child: const Text('Resolve'),
          )
        else if (t != null)
          TextButton(
            key: const ValueKey('thread-reopen'),
            onPressed: _busy == null
                ? () => _act(
                    _Action.reopen,
                    () => widget.api.reopenThread(widget.aid, widget.tid),
                    'Couldn’t reopen it',
                  )
                : null,
            child: const Text('Reopen'),
          ),
      ],
      body: SafeArea(top: false, bottom: false, child: _body(context, t)),
    );
  }

  /// [child] in the centred reading column.
  Widget _column(Widget child) => Align(
    alignment: Alignment.topCenter,
    child: ConstrainedBox(
      constraints: const BoxConstraints(maxWidth: ClaxLayout.reading),
      child: child,
    ),
  );

  /// "‹ Run 2 of 3 ›": the place of this thread among the change's.
  Widget _runSwitcher(BuildContext context, List<String> run, int at) {
    final theme = Theme.of(context);
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: ClaxSpace.s8),
      child: Row(
        mainAxisAlignment: MainAxisAlignment.center,
        children: [
          IconButton(
            key: const ValueKey('thread-run-previous'),
            tooltip: 'Previous thread',
            onPressed: at > 0 ? () => widget.onRun!(run[at - 1]) : null,
            icon: const Icon(Icons.chevron_left_rounded),
          ),
          Text(
            'Run ${at + 1} of ${run.length}',
            key: const ValueKey('thread-run-place'),
            style: theme.textTheme.labelLarge?.copyWith(
              color: claxPalette(context).muted,
            ),
          ),
          IconButton(
            key: const ValueKey('thread-run-next'),
            tooltip: 'Next thread',
            onPressed: at < run.length - 1
                ? () => widget.onRun!(run[at + 1])
                : null,
            icon: const Icon(Icons.chevron_right_rounded),
          ),
        ],
      ),
    );
  }

  Widget _body(BuildContext context, ThreadView? t) {
    if (_gone) {
      return _message(context, Icons.forum_outlined, 'This thread is gone');
    }
    if (t == null) {
      final error = _loadError;
      if (error == null) {
        return const Center(child: CircularProgressIndicator());
      }
      return _message(
        context,
        Icons.cloud_off_outlined,
        error,
        action: FilledButton.icon(
          onPressed: () => unawaited(_load()),
          icon: const Icon(Icons.refresh),
          label: const Text('Try again'),
        ),
      );
    }
    final now = widget.now();
    final run = widget.run;
    final at = run.indexOf(widget.tid);
    final gutter = ClaxBreakpoints.gutter(context);
    return Column(
      children: [
        if (run.length > 1 && at >= 0 && widget.onRun != null)
          _column(_runSwitcher(context, run, at)),
        Expanded(
          // Laid out whole (a thread is short), so landing knows where its
          // end and each comment are.
          child: _column(
            SingleChildScrollView(
              key: const ValueKey('thread-list'),
              controller: _scroll,
              padding: EdgeInsets.fromLTRB(gutter, ClaxSpace.s8, gutter, 16),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  if (widget.waitingForConnection case final w?)
                    ValueListenableBuilder(
                      valueListenable: w,
                      builder: (context, waiting, _) =>
                          _statusCard(
                            context,
                            t,
                            offline: waiting.contains(widget.tid),
                          ) ??
                          const SizedBox.shrink(),
                    )
                  else
                    ?_statusCard(context, t),
                  if (_planBanner(context, t) case final banner?) ...[
                    const SizedBox(height: 10),
                    banner,
                  ],
                  if (_clip != null) ...[
                    const SizedBox(height: 12),
                    _clipView(context, _clip!),
                  ],
                  if (t.addressedIn.isNotEmpty) ...[
                    const SizedBox(height: 12),
                    Wrap(
                      spacing: 8,
                      runSpacing: 8,
                      children: [
                        for (final n in t.addressedIn)
                          ActionChip(
                            key: ValueKey('changed-in-$n'),
                            avatar: const Icon(
                              Icons.visibility_outlined,
                              size: 18,
                            ),
                            label: Text('Changed in v$n'),
                            onPressed: () => widget.onPreview(n),
                          ),
                      ],
                    ),
                  ],
                  const SizedBox(height: 16),
                  for (final c in t.comments) _comment(context, t, c, now),
                ],
              ),
            ),
          ),
        ),
        if (_held case final n? when widget.publishAndReply != null)
          _heldCard(context, n),
        if (_approval case final r?) _approvalLine(context, r),
        if (widget.replies) _composer(context) else _commentsOff(context),
      ],
    );
  }

  Widget _message(
    BuildContext context,
    IconData icon,
    String text, {
    Widget? action,
  }) {
    final theme = Theme.of(context);
    return Center(
      child: SingleChildScrollView(
        padding: const EdgeInsets.all(32),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            Icon(icon, size: 40, color: theme.colorScheme.onSurfaceVariant),
            const SizedBox(height: 16),
            Text(
              text,
              textAlign: TextAlign.center,
              style: theme.textTheme.titleMedium,
            ),
            if (action != null) ...[const SizedBox(height: 20), action],
          ],
        ),
      ),
    );
  }

  /// Whether [t]'s failed change offers Keep going: its last comment is a
  /// limit stop's reply with the Keep going line ([isKeepGoingReply]).
  bool _keepGoing(ThreadView t) =>
      widget.onRetry != null &&
      t.comments.isNotEmpty &&
      isKeepGoingReply(t.comments.last);

  /// The card above the conversation saying where [t] stands; null for a
  /// failed change, which its reply shows ([_comment]).
  Widget? _statusCard(
    BuildContext context,
    ThreadView t, {
    bool offline = false,
  }) {
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    var status = threadStatus(t);
    final pending =
        status == ThreadStatus.working || status == ThreadStatus.sent;
    final stopped = pending && (widget.isStopped?.call(widget.tid) ?? false);
    final waiting = offline && pending && !stopped;
    // A change that stopped at a limit offers Keep going, whether it
    // published part of itself (replied) or nothing (failed).
    final keepGoing =
        _keepGoing(t) &&
        (status == ThreadStatus.failed || status == ThreadStatus.replied);
    final retrying =
        _retriedAt != null && (status == ThreadStatus.failed || keepGoing);
    if (retrying) status = ThreadStatus.working;
    final look = switch (status) {
      _ when stopped => (
        Icons.cancel_outlined,
        scheme.surfaceContainerHighest,
        scheme.onSurface,
        'Cancelled',
        'Clax will not make this change. Send it again to have it made.',
      ),
      _ when waiting => (
        Icons.cloud_off_outlined,
        scheme.surfaceContainerHighest,
        scheme.onSurface,
        'Waiting for Claude',
        'Clax goes on by itself once Claude can be reached.',
      ),
      ThreadStatus.unsent => (
        Icons.outbox_outlined,
        scheme.surfaceContainerHighest,
        scheme.onSurface,
        'Not sent to Clax',
        'Only you see it. Send it to have Clax make the change.',
      ),
      ThreadStatus.sent => (
        Icons.schedule_send_outlined,
        scheme.secondaryContainer,
        scheme.onSecondaryContainer,
        'Sent to Clax',
        'Waiting for Clax to pick it up.',
      ),
      ThreadStatus.working => (
        Icons.autorenew,
        scheme.secondaryContainer,
        scheme.onSecondaryContainer,
        retrying
            ? (keepGoing ? 'Keeping going' : 'Trying again')
            : 'Clax is working on it',
        'The app stays as it is until the change lands.',
      ),
      ThreadStatus.replied => (
        Icons.forum_outlined,
        scheme.secondaryContainer,
        scheme.onSecondaryContainer,
        'Clax replied',
        keepGoing
            ? 'Only part of the change landed: Keep going builds the rest.'
            : 'Reply to ask for more, or resolve it.',
      ),
      ThreadStatus.failed => null,
      ThreadStatus.resolved => (
        Icons.check_circle_outline,
        scheme.surfaceContainerHighest,
        scheme.onSurfaceVariant,
        'Resolved',
        'Reopen it to ask for more.',
      ),
    };
    if (look == null) return null;
    final (icon, bg, fg, title, line) = look;
    final Widget? action = switch (status) {
      _ when stopped =>
        widget.onRetry == null
            ? null
            : FilledButton.icon(
                key: const ValueKey('thread-send-again'),
                onPressed: () => unawaited(_retry()),
                icon: const Icon(Icons.send, size: 18),
                label: const Text('Send again'),
              ),
      _ when waiting && (widget.onCancel != null || widget.onTryNow != null) =>
        Wrap(
          spacing: ClaxSpace.s8,
          children: [
            if (widget.onCancel case final cancel?)
              ClaxButton(
                key: const ValueKey('thread-cancel'),
                label: 'Cancel',
                onPressed: () {
                  cancel();
                  setState(() {});
                },
              ),
            if (widget.onTryNow case final tryNow?)
              ClaxButton(
                key: const ValueKey('thread-try-now'),
                label: 'Try now',
                kind: ClaxButtonKind.tonal,
                onPressed: tryNow,
              ),
          ],
        ),
      ThreadStatus.unsent => FilledButton.icon(
        key: const ValueKey('send-to-clax'),
        onPressed: _busy == null
            ? () => _act(
                _Action.send,
                () => widget.api.sendThread(widget.aid, widget.tid),
                'Couldn’t send it to Clax',
              )
            : null,
        icon: const Icon(Icons.send, size: 18),
        label: const Text('Send to Clax'),
      ),
      ThreadStatus.replied when keepGoing => FilledButton.icon(
        key: const ValueKey('thread-keep-going'),
        onPressed: () => unawaited(_retry()),
        icon: const Icon(Icons.play_arrow, size: 18),
        label: const Text('Keep going'),
      ),
      _ => null,
    };
    return Material(
      key: ValueKey(
        'thread-status-${stopped
            ? 'stopped'
            : waiting
            ? 'offline'
            : status.name}',
      ),
      color: bg,
      borderRadius: BorderRadius.circular(16),
      child: Padding(
        padding: const EdgeInsets.fromLTRB(14, 12, 14, 12),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Row(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Padding(
                  padding: const EdgeInsets.only(top: 2),
                  child: Icon(icon, size: 20, color: fg),
                ),
                const SizedBox(width: 10),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(
                        title,
                        style: theme.textTheme.titleSmall?.copyWith(color: fg),
                      ),
                      if (line.isNotEmpty) ...[
                        const SizedBox(height: 2),
                        Text(
                          line,
                          style: theme.textTheme.bodySmall?.copyWith(color: fg),
                        ),
                      ],
                    ],
                  ),
                ),
              ],
            ),
            if (action != null) ...[
              const SizedBox(height: 10),
              Align(alignment: Alignment.centerRight, child: action),
            ],
          ],
        ),
      ),
    );
  }

  Widget? _planBanner(BuildContext context, ThreadView t) {
    final plan = _plan;
    if (plan == null) return null;
    final relevant =
        t.comments.any(isPlannedStopReply) ||
        buildGoing(_buildState) ||
        plan.todo.isNotEmpty;
    if (!relevant) return null;
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    final count = planCount(plan);
    final title = count.total == 0
        ? 'Plan'
        : 'Plan · ${count.done} of ${count.total} done';
    return Material(
      key: const ValueKey('thread-plan-banner'),
      color: scheme.surfaceContainerHigh,
      borderRadius: BorderRadius.circular(16),
      child: Padding(
        padding: const EdgeInsets.fromLTRB(14, 12, 14, 12),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Row(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Padding(
                  padding: const EdgeInsets.only(top: 2),
                  child: Icon(
                    Icons.checklist_rounded,
                    size: 20,
                    color: scheme.primary,
                  ),
                ),
                const SizedBox(width: 10),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(title, style: theme.textTheme.titleSmall),
                      const SizedBox(height: 2),
                      Text(
                        buildHeadline(plan, _buildState),
                        style: theme.textTheme.bodySmall?.copyWith(
                          color: scheme.onSurfaceVariant,
                        ),
                      ),
                    ],
                  ),
                ),
              ],
            ),
            const SizedBox(height: 10),
            Align(
              alignment: Alignment.centerRight,
              child: ClaxButton(
                key: const ValueKey('thread-view-plan-banner'),
                kind: ClaxButtonKind.tonal,
                label: 'View plan',
                onPressed: _openPlan,
              ),
            ),
          ],
        ),
      ),
    );
  }

  Widget _clipView(BuildContext context, Uint8List png) {
    final scheme = Theme.of(context).colorScheme;
    return Align(
      alignment: Alignment.centerLeft,
      child: Container(
        key: const ValueKey('thread-clip'),
        constraints: const BoxConstraints(maxHeight: 220),
        decoration: BoxDecoration(
          border: Border.all(color: scheme.outlineVariant),
          borderRadius: BorderRadius.circular(12),
        ),
        clipBehavior: Clip.antiAlias,
        child: Image.memory(
          png,
          fit: BoxFit.contain,
          gaplessPlayback: true,
          semanticLabel: 'What the comment was made on',
        ),
      ),
    );
  }

  Widget _comment(
    BuildContext context,
    ThreadView t,
    ThreadComment c,
    DateTime now,
  ) {
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    final p = claxPalette(context);
    final agent = c.byAgent;
    final owner = _owner;
    final name = agent
        ? 'Clax'
        : (owner != null && c.authorPublicId == owner) || c.authorName.isEmpty
        ? 'You'
        : c.authorName;
    final failed = isAppFailureReply(c);
    // A failure, or a limit stop's progress, reads as one line, with the
    // rest under Details.
    final reply =
        failed ||
            (agent &&
                c.viaHarness == appHarness &&
                parseLimitProgress(c.body ?? '') != null)
        ? parseFailureReply(c.body ?? '')
        : null;
    final raw = reply != null && DeveloperScope.of(context) ? reply.raw : null;
    final hasDetails = reply != null && (reply.hasDetails || raw != null);
    final open = hasDetails && _openDetails.contains(c.id);
    final verbs = ClaxVerbs.of(context);
    // The person's own reads carry every comment's words.
    final words = c.body ?? '';
    final text = agent ? keepGoingIn(reply?.line ?? words, verbs) : words;
    final bubble = failed
        ? p.card
        : agent
        ? scheme.secondaryContainer
        : scheme.surfaceContainerHigh;
    final onBubble = failed
        ? p.fg
        : agent
        ? scheme.onSecondaryContainer
        : scheme.onSurface;
    final time = relativeTime(c.createdAt, now);
    final lit = _glow && _highlighted == c.id;

    // Retry or Keep going, on the failure that ends the thread.
    final acts =
        failed &&
        t.comments.last.id == c.id &&
        threadStatus(t) == ThreadStatus.failed &&
        widget.onRetry != null &&
        _retriedAt == null;
    final Widget? action = !acts
        ? null
        : _keepGoing(t)
        ? ClaxButton(
            key: const ValueKey('thread-keep-going'),
            label: 'Keep going',
            icon: Icons.play_arrow,
            kind: ClaxButtonKind.primary,
            isDefault: true,
            onPressed: () => unawaited(_retry()),
          )
        : reply!.spentLimit
        ? null
        : ClaxButton(
            key: const ValueKey('thread-retry'),
            label: 'Retry',
            icon: Icons.refresh,
            kind: ClaxButtonKind.tonal,
            onPressed: () => unawaited(_retry()),
          );
    final Widget? toggle = !hasDetails
        ? null
        : Semantics(
            expanded: open,
            child: ClaxButton(
              key: const ValueKey('failure-details'),
              label: 'Details',
              icon: open ? Icons.expand_less : Icons.expand_more,
              onPressed: () => setState(
                () => open
                    ? _openDetails.remove(c.id)
                    : _openDetails.add(c.id),
              ),
            ),
          );

    final body = Text(
      text,
      style: theme.textTheme.bodyMedium?.copyWith(color: onBubble),
    );
    final content = Padding(
      padding: const EdgeInsets.fromLTRB(12, 9, 12, 10),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          ExcludeSemantics(
            child: failed
                ? Row(
                    key: const ValueKey('failure-reply'),
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Padding(
                        padding: const EdgeInsets.only(top: 1),
                        child: Icon(
                          Icons.error_outline,
                          size: 18,
                          color: p.danger,
                        ),
                      ),
                      const SizedBox(width: 8),
                      Expanded(child: body),
                    ],
                  )
                : body,
          ),
          if (action != null || toggle != null) ...[
            const SizedBox(height: 6),
            Wrap(
              spacing: 4,
              runSpacing: 4,
              crossAxisAlignment: WrapCrossAlignment.center,
              children: [?action, ?toggle],
            ),
          ],
          if (open)
            _details(context, reply, raw, onBubble),
        ],
      ),
    );
    const shape = BorderRadius.only(
      topRight: Radius.circular(14),
      bottomLeft: Radius.circular(14),
      bottomRight: Radius.circular(14),
      topLeft: Radius.circular(4),
    );
    final Widget box = failed
        // A neutral card with a danger rule down its left edge.
        ? DecoratedBox(
            decoration: BoxDecoration(
              color: bubble,
              borderRadius: shape,
              border: Border.all(color: p.border),
            ),
            child: ClipRRect(
              borderRadius: shape,
              child: IntrinsicHeight(
                child: Row(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    SizedBox(width: 3, child: ColoredBox(color: p.danger)),
                    Expanded(child: content),
                  ],
                ),
              ),
            ),
          )
        : DecoratedBox(
            decoration: BoxDecoration(color: bubble, borderRadius: shape),
            child: content,
          );
    return Semantics(
      key: ValueKey('comment-${agent ? 'agent' : 'person'}-${c.id}'),
      container: true,
      label: [
        name,
        if (c.remoteOrigin case final source?) 'on $source',
        if (time.isNotEmpty) time,
        if (failed) 'failed',
        text,
      ].join(', '),
      child: AnimatedContainer(
        key: _commentKeys.putIfAbsent(c.id, GlobalKey.new),
        duration: const Duration(milliseconds: 700),
        curve: Curves.easeOut,
        margin: const EdgeInsets.only(bottom: 2),
        padding: const EdgeInsets.all(6),
        decoration: BoxDecoration(
          color: lit
              ? scheme.primaryContainer.withValues(alpha: 0.7)
              : scheme.primaryContainer.withValues(alpha: 0),
          borderRadius: BorderRadius.circular(16),
        ),
        child: Row(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            CircleAvatar(
              radius: 16,
              backgroundColor: agent
                  ? scheme.primary
                  : scheme.tertiaryContainer,
              foregroundColor: agent
                  ? scheme.onPrimary
                  : scheme.onTertiaryContainer,
              child: agent
                  ? const Icon(Icons.auto_awesome, size: 16)
                  : ExcludeSemantics(
                      child: Text(
                        name.characters.first.toUpperCase(),
                        style: const TextStyle(fontWeight: FontWeight.w600),
                      ),
                    ),
            ),
            const SizedBox(width: 10),
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  ExcludeSemantics(
                    child: Wrap(
                      spacing: 8,
                      crossAxisAlignment: WrapCrossAlignment.end,
                      children: [
                        Text(
                          name,
                          style: theme.textTheme.labelLarge?.copyWith(
                            color: agent ? scheme.primary : null,
                          ),
                        ),
                        if (c.remoteOrigin case final source?)
                          _SourceTag(
                            source,
                            key: ValueKey('comment-source-${c.id}'),
                          ),
                        if (time.isNotEmpty)
                          Text(
                            time,
                            style: theme.textTheme.labelSmall?.copyWith(
                              color: scheme.onSurfaceVariant,
                            ),
                          ),
                        if (failed)
                          Text(
                            'failed',
                            style: theme.textTheme.labelSmall?.copyWith(
                              color: p.danger,
                              fontWeight: FontWeight.w700,
                            ),
                          ),
                      ],
                    ),
                  ),
                  const SizedBox(height: 4),
                  box,
                ],
              ),
            ),
          ],
        ),
      ),
    );
  }

  /// What a failure or a limit stop's reply keeps under Details: the
  /// stops and the cost ("Stopped twice · $2.10 of $6 used"), the files
  /// changed with their lines, the notes as Markdown, and last [raw].
  Widget _details(
    BuildContext context,
    FailureReply r,
    String? raw,
    Color fg,
  ) {
    final theme = Theme.of(context);
    final p = claxPalette(context);
    final small = theme.textTheme.bodySmall?.copyWith(color: fg);
    final muted = theme.textTheme.bodySmall?.copyWith(color: p.muted);
    final mono = _mono(context);
    Widget heading(String s) => Padding(
      padding: const EdgeInsets.only(top: 10, bottom: 4),
      child: Text(
        s,
        style: theme.textTheme.labelMedium?.copyWith(color: p.muted),
      ),
    );
    String usd(double v) =>
        v == v.roundToDouble() ? v.toStringAsFixed(0) : v.toStringAsFixed(2);
    final cost = r.costUsd == null || r.capUsd == null
        ? null
        : '${r.stops == null ? '' : 'Stopped ${timesWords(r.stops!)} · '}'
              '\$${r.costUsd!.toStringAsFixed(2)} of \$${usd(r.capUsd!)} used';
    return Padding(
      key: const ValueKey('failure-details-open'),
      padding: const EdgeInsets.only(top: 2),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          if (cost != null) ...[const SizedBox(height: 6), Text(cost, style: small)],
          if (r.files.isNotEmpty) ...[
            heading('Changed'),
            for (final f in r.files)
              Padding(
                padding: const EdgeInsets.symmetric(vertical: 1),
                child: Row(
                  children: [
                    Expanded(
                      child: Text(
                        f.path,
                        style: small?.merge(mono),
                        overflow: TextOverflow.ellipsis,
                      ),
                    ),
                    if (f.added > 0 || f.removed > 0) ...[
                      const SizedBox(width: 8),
                      Text(
                        [
                          if (f.added > 0) '+${f.added}',
                          if (f.removed > 0) '−${f.removed}',
                        ].join(' '),
                        style: muted?.copyWith(
                          fontFeatures: const [FontFeature.tabularFigures()],
                        ),
                      ),
                    ],
                  ],
                ),
              ),
            if (r.moreFiles > 0) Text('and ${r.moreFiles} more', style: muted),
          ],
          if (r.notes.isNotEmpty) ...[
            heading('Notes'),
            for (final n in r.notes)
              ..._markdown(n, small, mono, bullet: true),
          ],
          if (raw != null) ...[
            heading('Error'),
            SelectableText(
              raw,
              style: small?.merge(mono),
            ),
          ],
        ],
      ),
    );
  }

  Widget _composer(BuildContext context) {
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    final note = _actionError ?? _voiceNote;
    final noteIsError = _actionError != null || _voiceNote != null;
    final canSend = _reply.text.trim().isNotEmpty && _busy == null;
    return Material(
      color: scheme.surfaceContainerLow,
      child: SafeArea(
        top: false,
        child: _column(
          Padding(
            key: const ValueKey('thread-reply-bar'),
            padding: const EdgeInsets.fromLTRB(8, 8, 8, 8),
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                if (note != null)
                  Padding(
                    padding: const EdgeInsets.fromLTRB(8, 0, 8, 6),
                    child: Text(
                      note,
                      key: const ValueKey('reply-note'),
                      style: theme.textTheme.bodySmall?.copyWith(
                        color: noteIsError ? scheme.error : null,
                      ),
                    ),
                  ),
                Row(
                  crossAxisAlignment: CrossAxisAlignment.end,
                  children: [
                    IconButton.filledTonal(
                      key: const ValueKey('reply-mic'),
                      tooltip: _listening ? 'Stop' : 'Dictate',
                      style: _listening
                          ? IconButton.styleFrom(
                              backgroundColor: scheme.primary,
                              foregroundColor: scheme.onPrimary,
                            )
                          : null,
                      onPressed: () => unawaited(_toggleMic()),
                      icon: Icon(_listening ? Icons.graphic_eq : Icons.mic_none),
                    ),
                    const SizedBox(width: 6),
                    Expanded(
                      child: TextField(
                        key: const ValueKey('reply-field'),
                        controller: _reply,
                        focusNode: _focus,
                        minLines: 1,
                        maxLines: 5,
                        textCapitalization: TextCapitalization.sentences,
                        decoration: InputDecoration(
                          hintText: _listening ? 'Listening…' : 'Reply',
                          filled: true,
                          fillColor: scheme.surfaceContainerHighest,
                          isDense: true,
                          contentPadding: const EdgeInsets.symmetric(
                            horizontal: 14,
                            vertical: 12,
                          ),
                          border: OutlineInputBorder(
                            borderRadius: BorderRadius.circular(22),
                            borderSide: BorderSide.none,
                          ),
                        ),
                      ),
                    ),
                    const SizedBox(width: 6),
                    IconButton.filled(
                      key: const ValueKey('reply-send'),
                      tooltip: 'Send',
                      onPressed: canSend ? () => unawaited(_send()) : null,
                      icon: _busy == _Action.reply
                          ? const SizedBox.square(
                              dimension: 18,
                              child: CircularProgressIndicator(strokeWidth: 2),
                            )
                          : const Icon(Icons.send),
                    ),
                  ],
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}

/// [md] as widgets: each line opening "- " or "* " a bullet, other lines
/// paragraphs, `**bold**` and `` `code` `` inline. With [bullet], a
/// paragraph line is a bullet too (one note of a list).
List<Widget> _markdown(
  String md,
  TextStyle? style,
  TextStyle mono, {
  bool bullet = false,
}) {
  Widget item(String s, {required bool dot}) => Padding(
    padding: const EdgeInsets.symmetric(vertical: 1),
    child: dot
        ? Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              SizedBox(width: 14, child: Text('•', style: style)),
              Expanded(child: Text.rich(_inline(s, style, mono))),
            ],
          )
        : Text.rich(_inline(s, style, mono)),
  );
  final lines = md
      .split('\n')
      .map((l) => l.trimRight())
      .where((l) => l.trim().isNotEmpty)
      .toList();
  final listed = lines.any((l) => RegExp(r'^\s*[-*] ').hasMatch(l));
  return [
    for (final l in lines)
      switch (RegExp(r'^\s*[-*] (.*)$').firstMatch(l)) {
        final m? => item(m[1]!, dot: true),
        // A note that is its own list keeps its lead line plain.
        _ => item(l.trim(), dot: bullet && !listed),
      },
  ];
}

/// The platform's monospace family ([ClaxType.mono]), at the size of the
/// text around it.
TextStyle _mono(BuildContext context) {
  final mono = ClaxType.mono(Theme.of(context).platform);
  return TextStyle(
    fontFamily: mono.fontFamily,
    fontFamilyFallback: mono.fontFamilyFallback,
  );
}

/// [s]'s `**bold**` and `` `code` `` spans in [style], code in [mono].
TextSpan _inline(String s, TextStyle? style, TextStyle mono) {
  final spans = <TextSpan>[];
  var at = 0;
  for (final m in RegExp(r'\*\*(.+?)\*\*|`([^`]+)`').allMatches(s)) {
    if (m.start > at) spans.add(TextSpan(text: s.substring(at, m.start)));
    spans.add(
      m[1] != null
          ? TextSpan(
              text: m[1],
              style: const TextStyle(fontWeight: FontWeight.w600),
            )
          : TextSpan(text: m[2], style: mono),
    );
    at = m.end;
  }
  if (at < s.length) spans.add(TextSpan(text: s.substring(at)));
  return TextSpan(style: style, children: spans);
}

/// Where a comment came from, beside its author: the remote a linked
/// app's public copy is on (`clax.dev`).
class _SourceTag extends StatelessWidget {
  const _SourceTag(this.source, {super.key});

  final String source;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final scheme = theme.colorScheme;
    return DecoratedBox(
      decoration: BoxDecoration(
        border: Border.all(color: scheme.outlineVariant),
        borderRadius: BorderRadius.circular(6),
      ),
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: 5, vertical: 1),
        child: Text(
          source,
          style: theme.textTheme.labelSmall?.copyWith(
            color: scheme.onSurfaceVariant,
          ),
        ),
      ),
    );
  }
}
