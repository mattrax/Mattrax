import { describe, expect, it } from "vite-plus/test";
import { homeTarget } from "~/lib/tenants";

const tenant = (id: string, permissions: string[] = ["tenants:write"]) => ({
  id,
  name: id,
  permissions,
});

describe("homeTarget", () => {
  it("prefers the last tenant the caller can open", () => {
    expect(
      homeTarget({ tenants: [tenant("a"), tenant("b")], lastTenant: "b", canCreateTenants: true }),
    ).toBe("/t/b");
  });

  it("ignores a remembered tenant the caller can no longer open", () => {
    expect(
      homeTarget({ tenants: [tenant("a")], lastTenant: "gone", canCreateTenants: false }),
    ).toBe("/t/a");
  });

  it("skips tenants where the caller only self-enrolls", () => {
    const tenants = [tenant("enroll-only", ["devices:self-enroll"]), tenant("admin")];
    expect(homeTarget({ tenants, lastTenant: undefined, canCreateTenants: false })).toBe(
      "/t/admin",
    );
  });

  it("offers tenant creation only when allowed, and an empty state otherwise", () => {
    expect(homeTarget({ tenants: [], lastTenant: undefined, canCreateTenants: true })).toBe("/new");
    expect(homeTarget({ tenants: [], lastTenant: undefined, canCreateTenants: false })).toBeNull();
  });
});
