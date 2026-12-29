import { describe, expect, it } from "vite-plus/test";
import { homeTarget } from "~/lib/session/tenants";

const tenant = (id: string, permissions: string[] = ["tenants:write"]) => ({
  id,
  name: id,
  permissions,
});

describe("homeTarget", () => {
  it("prefers the last tenant the caller can open", () => {
    expect(
      homeTarget({ tenants: [tenant("a"), tenant("b")], lastTenant: "b", autoCreate: true }),
    ).toBe("/t/b");
  });

  it("ignores a remembered tenant the caller can no longer open", () => {
    expect(homeTarget({ tenants: [tenant("a")], lastTenant: "gone", autoCreate: false })).toBe(
      "/t/a",
    );
  });

  it("skips tenants where the caller only self-enrolls", () => {
    const tenants = [tenant("enroll-only", ["devices:self-enroll"]), tenant("admin")];
    expect(homeTarget({ tenants, lastTenant: undefined, autoCreate: false })).toBe("/t/admin");
  });

  it("goes to tenant creation only when every Mattrax account may create tenants", () => {
    expect(homeTarget({ tenants: [], lastTenant: undefined, autoCreate: true })).toBe("/new");
    expect(homeTarget({ tenants: [], lastTenant: undefined, autoCreate: false })).toBeNull();
  });
});
