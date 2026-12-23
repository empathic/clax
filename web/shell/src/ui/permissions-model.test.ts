import { describe, expect, it } from "vitest";
import { type PermissionsView, frameShareLine, framedIds, permissionRows, shareIds } from "./permissions-model";

const ID = "7q3k9mzx2b4t";
const view = (over: Partial<PermissionsView> = {}): PermissionsView => ({
  id: ID,
  version: 3,
  declared: {},
  in_force: {},
  approved: null,
  pending: null,
  net: { declared: [], waiting: [], grants: [], granted: false },
  sample: { granted: false, granted_at: null },
  db_read: [],
  ...over,
});
const base = `/api/artifacts/${ID}`;

describe("permissionRows", () => {
  it("rows_list_each_grant_with_its_revoke", () => {
    const rows = permissionRows(view({
      in_force: { net: { hosts: ["api.example.com"] }, sample: {}, shell: {} },
      approved: { version: 3, capabilities: { net: { hosts: ["api.example.com"] }, sample: {}, shell: {} }, approved_at: "2026-10-01T00:00:00Z", by: "owner" },
      net: { declared: ["api.example.com"], waiting: [], grants: [{ host: "api.example.com", granted_at: "2026-10-02T12:00:00Z" }], granted: true },
      sample: { granted: true, granted_at: "2026-10-03T12:00:00Z" },
      db_read: [{ source_id: "srcsrcsrc123", title: "Budget", granted_at: "2026-10-04T12:00:00Z" }],
    }), "granted");
    expect(rows.map(r => r.label)).toEqual(["The internet (api.example.com)", "Claude", "Budget's data", "Clax's controls", "Comments by the page"]);
    expect(rows.map(r => r.revoke)).toEqual([
      { method: "DELETE", path: `${base}/net-grants` },
      { method: "DELETE", path: `${base}/sample-grant` },
      { method: "DELETE", path: `${base}/db-grants/srcsrcsrc123` },
      { method: "DELETE", path: `${base}/capability-approval/shell` },
      "local",
    ]);
    expect(rows[0].state).toBe("Allowed since Oct 2, 2026");
    expect(rows[1].state).toBe("Allowed since Oct 3, 2026");
    expect(rows[3].state).toBe("Approved for v3");
  });

  it("a_declared_host_not_granted_asks_on_first_use", () => {
    const rows = permissionRows(view({ net: { declared: ["api.example.com"], waiting: [], grants: [], granted: false } }), null);
    expect(rows).toEqual([{ key: "net", label: "The internet (api.example.com)", state: "Asks on first use", revoke: null }]);
  });

  it("a_declared_wildcard_is_named_any_site", () => {
    const rows = permissionRows(view({ net: { declared: ["*"], waiting: [], grants: [{ host: "*", granted_at: "2026-10-02T12:00:00Z" }], granted: true } }), null);
    expect(rows.map(r => r.label)).toEqual(["The internet (any site)"]);
    expect(rows[0].revoke).not.toBeNull();
  });

  it("pending_items_come_first", () => {
    const rows = permissionRows(view({
      pending: { version: 3, capabilities: ["shell"], hosts: [], declaration_sha256: "abc" },
      sample: { granted: true, granted_at: "2026-10-03T12:00:00Z" },
    }), null);
    expect(rows[0]).toMatchObject({ label: "Clax's controls", state: "Waiting for approval", revoke: null });
    expect(rows[1].label).toBe("Claude");
  });

  it("claxen_the_page_waits_to_frame_and_frames_are_rows_like_net_hosts", () => {
    const B = "8r4m0nay3c5v", C = "2b4t7q3k9mzx";
    const p = view({
      declared: { frame: { sites: [B, C] } },
      in_force: { frame: { sites: [B] } },
      approved: { version: 2, capabilities: { frame: { sites: [B] } }, approved_at: "2026-10-01T00:00:00Z", by: "owner" },
      pending: { version: 3, capabilities: [], hosts: [], frames: [C], declaration_sha256: "abc" },
    });
    expect(framedIds(p)).toEqual([C, B]);
    expect(shareIds(p)).toEqual([]);
    expect(permissionRows(p, null, { titles: new Map([[B, "Budget"]]), closed: new Set() })).toEqual([
      { key: "pending:frame", label: `Other claxen (${C})`, state: "Waiting for approval", revoke: null },
      { key: "approved:frame", label: `Other claxen (“Budget” (${B}))`, state: "Approved for v2", revoke: { method: "DELETE", path: `${base}/capability-approval/frame` } },
    ]);
    // The approved row says which of its claxen do not let the page show them; a waiting one is said in the approval dialog.
    const closed = permissionRows(p, null, { titles: new Map([[B, "Budget"]]), closed: new Set([B, C]) });
    expect(closed.map(r => [r.key, r.note])).toEqual([
      ["pending:frame", undefined],
      ["approved:frame", { id: ID, text: `“Budget” (${B}) does not yet let this clax show it, so its frame stays blocked. To change that, its maker or their agent must publish it with this clax's ID in frame.share:` }],
    ]);
    // An approval that holds no site the active declaration keeps shows none.
    expect(permissionRows(view({ approved: { version: 2, capabilities: { frame: { share: "*" } }, approved_at: "2026-10-01T00:00:00Z", by: "owner" }, in_force: { frame: { share: "*" } } }), null)).toEqual([]);
  });

  it("frame_share_is_one_line_naming_who_may_show_it", () => {
    const B = "8r4m0nay3c5v";
    expect(frameShareLine(view())).toBeNull();
    expect(frameShareLine(view({ in_force: { frame: { share: [] } } }))).toBeNull();
    const listed = view({ in_force: { frame: { share: [B, ID.replace("7", "9")] } } });
    expect(shareIds(listed)).toEqual([B, ID.replace("7", "9")]);
    // One it also frames is read as a framed one.
    expect(shareIds({ ...listed, in_force: { frame: { sites: [B], share: [B, ID.replace("7", "9")] } } })).toEqual([ID.replace("7", "9")]);
    expect(frameShareLine(listed, new Map([[B, "Budget"]]))).toBe(`This clax's declaration lets these claxen show it inside their pages: “Budget” (${B}), ${ID.replace("7", "9")}.`);
    const any = view({ in_force: { frame: { share: "*" } } });
    expect(shareIds(any)).toEqual([]);
    expect(frameShareLine(any)).toBe("This clax's declaration lets any website show it inside its pages, even while you are signed in to it.");
  });
});
