import { describe, expect, it } from "vitest";
import { Schema } from "effect";
import { DeviceId, GroupId, newId, PolicyId, TenantId } from "../src/index.ts";

describe("typed identifiers", () => {
  it("generates a prefixed identifier with a fresh suffix", () => {
    const first = TenantId.make();
    const second = TenantId.make();

    expect(first).toMatch(/^tn_[0-9a-f]{24}$/);
    expect(first).not.toBe(second);
    expect(newId()).toMatch(/^[0-9a-f]{24}$/);
  });

  it("keeps prefixes distinct without rejecting legacy wire values", () => {
    const tenant = TenantId.make();
    const device = DeviceId.make();

    expect(tenant.startsWith("tn_")).toBe(true);
    expect(device.startsWith("dv_")).toBe(true);

    // Wire brands are nominal only: legacy and test ids stay decodable.
    expect(TenantId.is("legacy-segment")).toBe(true);
    expect(DeviceId.is("legacy-segment")).toBe(true);
    expect(Schema.is(TenantId.schema)(tenant)).toBe(true);
    expect(Schema.is(DeviceId.schema)(tenant)).toBe(true);
  });

  it("brands URL segments without changing their value", () => {
    expect(TenantId.fromParam("legacy-segment")).toBe("legacy-segment");
  });

  it("rejects mixing identifier kinds at compile time", () => {
    const tenant = TenantId.make();
    // @ts-expect-error a tenant id is not a device id
    const device: DeviceId = tenant;
    expect(device).toBe(tenant);
  });

  it("keeps every entity kind distinct at compile time", () => {
    const device = DeviceId.make();

    // @ts-expect-error a device id is not a tenant id
    const tenant: TenantId = device;
    // @ts-expect-error a device id is not a policy id
    const policy: PolicyId = device;
    // @ts-expect-error a policy id is not a group id
    const group: GroupId = PolicyId.make();

    expect([tenant, policy, group]).toBeDefined();
  });
});
