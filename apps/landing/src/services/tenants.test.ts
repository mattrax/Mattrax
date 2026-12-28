import { describe, expect, it } from "vite-plus/test";
import { serverViewFrom } from "./tenants";

const KEY = `sha256:${"a".repeat(64)}`;

describe("server views", () => {
  it("shows a server offline without an origin or an access answer", () => {
    expect(serverViewFrom(KEY, null, null, true)).toEqual({ view: { status: "offline", server_key: KEY, origin: null }, forget: false });
    expect(serverViewFrom(KEY, "https://mdm.example", null, true)).toEqual({
      view: { status: "offline", server_key: KEY, origin: "https://mdm.example" },
      forget: false,
    });
  });

  it("forgets a route when the server grants no tenants", () => {
    expect(serverViewFrom(KEY, "https://mdm.example", { tenants: [] }, true)).toEqual({ view: null, forget: true });
  });

  it("shows tenants sorted by name and then ID", () => {
    const tenants = [
      { tenant_id: "tnt_b", name: "Beta", permissions: ["devices:manage"] },
      { tenant_id: "tnt_c", name: "Alpha", permissions: [] },
      { tenant_id: "tnt_a", name: "Alpha", permissions: ["billing:manage"] },
    ];
    expect(serverViewFrom(KEY, "https://mdm.example", { tenants }, true)).toEqual({
      view: {
        status: "connected",
        server_key: KEY,
        origin: "https://mdm.example",
        hosted: true,
        tenants: [tenants[2], tenants[1], tenants[0]],
      },
      forget: false,
    });
  });
});
