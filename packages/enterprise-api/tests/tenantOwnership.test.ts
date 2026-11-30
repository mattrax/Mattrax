import { describe, expect, it } from "vitest";
import { assertTenantOwnsIds } from "@mattrax/enterprise-core";
import type { TestDb } from "./helpers.js";
import { makeDb, runEffect, schema } from "./helpers.js";

class OwnershipError extends Error {}

const db = (): TestDb =>
  makeDb({
    device: [
      { id: "device-a", organizationId: "tenant-a" },
      { id: "device-b", organizationId: "tenant-a" },
      { id: "device-other", organizationId: "tenant-b" },
    ],
  });

const assertDevices = (store: TestDb, tenantId: string, ids: ReadonlyArray<string>) =>
  runEffect(
    assertTenantOwnsIds(store, schema.device, tenantId, ids, () => new OwnershipError("not owned")),
  );

describe("tenant ownership checks", () => {
  it("accepts ids that belong to the tenant", async () => {
    await expect(
      assertDevices(db(), "tenant-a", ["device-a", "device-b"]),
    ).resolves.toBeUndefined();
  });

  it("counts a repeated id once", async () => {
    await expect(
      assertDevices(db(), "tenant-a", ["device-a", "device-a"]),
    ).resolves.toBeUndefined();
  });

  it("rejects a row from another tenant", async () => {
    await expect(
      assertDevices(db(), "tenant-a", ["device-a", "device-other"]),
    ).rejects.toBeInstanceOf(OwnershipError);
  });

  it("rejects ids that do not exist", async () => {
    await expect(assertDevices(db(), "tenant-a", ["device-missing"])).rejects.toBeInstanceOf(
      OwnershipError,
    );
  });

  it("does nothing for an empty selection", async () => {
    await expect(assertDevices(db(), "tenant-a", [])).resolves.toBeUndefined();
  });
});
