import 'package:clax_app/platform/apps/apps_grants.dart';
import 'package:clax_app/ui/app_inspector_permissions.dart';
import 'package:flutter_test/flutter_test.dart';

import '../support/fake_clock.dart';

void main() {
  test(
    'OtherAppsPermissions lists outgoing list/edit grants and incoming editors, and revokes/resets them',
    () async {
      final grants = AppsGrantStore.memory(clock: FakeClock());
      addTearDown(grants.dispose);

      const editor = 'editor000001';
      const target = 'target000001';
      const blocked = 'blockd000001';
      const deniedCaller = 'denyd0000001';

      await grants.setListGrant(editor, allowed: true);
      await grants.setEditGrant(editor, target, allowed: true);
      await grants.setEditGrant(editor, blocked, allowed: false);
      await grants.setEditGrant(deniedCaller, target, allowed: false);

      final source = OtherAppsPermissions(grants);
      expect(source.kind, 'other_apps');

      final titles = {
        editor: 'Theme Studio',
        target: 'Timer',
        blocked: 'Vault',
        deniedCaller: 'Untrusted',
      };

      // Editor view: outgoing list allow + outgoing edit allow + outgoing edit deny.
      final editorApp = InspectedApp(
        id: editor,
        title: 'Theme Studio',
        capabilities: const {'apps': {}, 'edit_apps': {}},
        titles: titles,
      );
      final editorRows = await source.load(editorApp);
      expect(editorRows.map((p) => (p.label, p.revokeLabel)), [
        ('Can see your list of apps', 'Revoke'),
        ('Can read and edit Timer', 'Revoke'),
        ('Not allowed to read or edit Vault', 'Reset'),
      ]);

      // Target view: incoming allowed editor only (not deniedCaller).
      final targetApp = InspectedApp(
        id: target,
        title: 'Timer',
        capabilities: const {},
        titles: titles,
      );
      final targetRows = await source.load(targetApp);
      expect(targetRows.map((p) => (p.label, p.revokeLabel)), [
        ('Theme Studio can read and edit this app', 'Revoke'),
      ]);

      // Revoking incoming editor on target clears the pair on both views.
      await targetRows.single.revoke!();
      expect(await source.load(targetApp), isEmpty);
      expect(grants.editGrant(editor, target), isNull);

      // Revoking list grant and resetting denied edit clears editor view.
      await editorRows.first.revoke!();
      await editorRows.last.revoke!();
      expect(await source.load(editorApp), isEmpty);

      // Denied list grant renders Reset row.
      await grants.setListGrant(editor, allowed: false);
      final deniedList = await source.load(editorApp);
      expect(deniedList.map((p) => (p.label, p.revokeLabel)), [
        ('Not allowed to see your list of apps', 'Reset'),
      ]);
      await deniedList.single.revoke!();
      expect(await source.load(editorApp), isEmpty);
    },
  );
}
