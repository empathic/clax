import { afterEach, describe, expect, it, vi } from "vitest";
import * as api from "./api";

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("spaces API", () => {
  it("calls each space endpoint with its method, path, and JSON body", async () => {
    const calls: { url: string; method: string; body: unknown }[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string, init?: RequestInit) => {
        const method = init?.method ?? "GET";
        const body = init?.body ? JSON.parse(String(init.body)) : undefined;
        calls.push({ url, method, body });
        return new Response(JSON.stringify({ ok: true }), { status: 200 });
      }),
    );

    await api.listSpaces();
    await api.createSpace("Design", "Mockups");
    await api.getSpace("sp_7q3k9mzx2b");
    await api.updateSpace("sp_7q3k9mzx2b", { name: "Product" });
    await api.setSpaceMember("sp_7q3k9mzx2b", { github_login: "sam-lee" }, "admin");
    await api.removeSpaceMember("sp_7q3k9mzx2b", "u_sam");
    await api.addSpaceArtifact("sp_7q3k9mzx2b", "7q3k9mzx2b4t");
    await api.removeSpaceArtifact("sp_7q3k9mzx2b", "7q3k9mzx2b4t");
    await api.deleteSpace("sp_7q3k9mzx2b");

    expect(calls).toEqual([
      { url: "/api/spaces", method: "GET", body: undefined },
      { url: "/api/spaces", method: "POST", body: { name: "Design", description: "Mockups" } },
      { url: "/api/spaces/sp_7q3k9mzx2b", method: "GET", body: undefined },
      { url: "/api/spaces/sp_7q3k9mzx2b", method: "PATCH", body: { name: "Product" } },
      {
        url: "/api/spaces/sp_7q3k9mzx2b/members",
        method: "POST",
        body: { github_login: "sam-lee", access: "admin" },
      },
      { url: "/api/spaces/sp_7q3k9mzx2b/members/u_sam", method: "DELETE", body: undefined },
      {
        url: "/api/spaces/sp_7q3k9mzx2b/artifacts",
        method: "POST",
        body: { artifact_id: "7q3k9mzx2b4t" },
      },
      { url: "/api/spaces/sp_7q3k9mzx2b/artifacts/7q3k9mzx2b4t", method: "DELETE", body: undefined },
      { url: "/api/spaces/sp_7q3k9mzx2b", method: "DELETE", body: undefined },
    ]);
  });
});
