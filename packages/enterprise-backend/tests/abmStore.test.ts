import { describe, expect, it } from "vitest";
import { makeAbmStore } from "../src/Apple/abmStore.ts";
import { makeDb, runEffect } from "./helpers.js";

const organizationId = "org-1";

describe("ABM Drizzle store", () => {
  it("persists the tenant credential and updates sync state", async () => {
    const db = makeDb();
    const store = makeAbmStore(db);

    await runEffect(
      store.insertTenant(organizationId, {
        encryptedToken: "sealed",
        appleOrgId: "apple-org-1",
        appleOrgName: "Acme",
        status: "active",
      }),
    );

    expect(db.store.apple_business_manager[0]).toMatchObject({
      organizationId,
      encryptedToken: "sealed",
      credentialType: "abm_api",
      appleOrgId: "apple-org-1",
      status: "active",
    });
    expect(db.store.apple_business_manager[0]).toHaveProperty("createdAt");
    expect(db.store.apple_business_manager[0]).toHaveProperty("updatedAt");

    const loaded = await runEffect(store.loadTenant(organizationId));
    expect(loaded).toMatchObject({ organizationId, appleOrgName: "Acme", status: "active" });

    await runEffect(
      store.updateTenant(organizationId, {
        status: "error",
        lastError: "Apple rejected the credential",
      }),
    );

    expect(db.store.apple_business_manager[0]).toMatchObject({
      status: "error",
      lastError: "Apple rejected the credential",
    });
  });

  it("does not update another tenant's credential row", async () => {
    const db = makeDb();
    const store = makeAbmStore(db);

    await runEffect(
      store.insertTenant("org-1", {
        encryptedToken: "sealed-1",
        status: "active",
        updatedAt: new Date("2026-01-01T00:00:00.000Z"),
      }),
    );
    await runEffect(
      store.insertTenant("org-2", {
        encryptedToken: "sealed-2",
        status: "active",
        updatedAt: new Date("2026-01-01T00:00:00.000Z"),
      }),
    );

    await runEffect(
      store.updateTenant("org-1", {
        status: "error",
        lastError: "org-1 failed",
        updatedAt: new Date("2026-01-02T00:00:00.000Z"),
      }),
    );

    const other = db.store.apple_business_manager.find(
      (row: { organizationId: string }) => row.organizationId === "org-2",
    );
    expect(other).toMatchObject({
      status: "active",
      encryptedToken: "sealed-2",
    });
  });

  it("inserts, updates and removes ABM device rows tenant-scoped", async () => {
    const db = makeDb();
    const store = makeAbmStore(db);
    const createdAt = new Date("2026-01-01T00:00:00.000Z");

    await runEffect(
      store.insertDevice(organizationId, {
        serial: "SERIAL-1",
        createdAt,
        abmDeviceId: "SERIAL-1",
        model: "MacBook Pro",
        deviceFamily: "Mac",
        os: "macOS",
        profileStatus: "assigned",
        enrollmentState: "ASSIGNED",
        deviceId: "device-1",
      }),
    );

    expect(db.store.abm_device[0]).toMatchObject({
      organizationId,
      serial: "SERIAL-1",
      model: "MacBook Pro",
      profileStatus: "assigned",
      enrollmentState: "ASSIGNED",
      deviceId: "device-1",
    });

    const loaded = await runEffect(store.findDevice(organizationId, "SERIAL-1"));
    expect(loaded).toMatchObject({ serial: "SERIAL-1", deviceFamily: "Mac" });

    await runEffect(
      store.updateDevice(organizationId, "SERIAL-1", {
        profileStatus: "removed",
        enrollmentState: "REMOVED",
        assignedProfileUuid: null,
      }),
    );

    expect(db.store.abm_device[0]).toMatchObject({
      profileStatus: "removed",
      enrollmentState: "REMOVED",
      assignedProfileUuid: null,
    });

    expect(await runEffect(store.listDevices(organizationId))).toHaveLength(1);
  });

  it("resolves checked-in device ids and clears the tenant inventory", async () => {
    const db = makeDb();
    const store = makeAbmStore(db);

    db.store.device.push(
      { id: "device-1", organizationId, serial: "SERIAL-1" },
      { id: "device-other", organizationId: "org-2", serial: "SERIAL-2" },
    );

    const ids = await runEffect(
      store.deviceIdsBySerial(organizationId, ["SERIAL-1", "SERIAL-2", "MISSING"]),
    );

    expect([...ids]).toEqual([["SERIAL-1", "device-1"]]);

    await runEffect(
      store.insertDevice(organizationId, {
        serial: "SERIAL-1",
        createdAt: new Date(),
      }),
    );
    await runEffect(
      store.insertTenant(organizationId, { encryptedToken: "sealed", status: "active" }),
    );

    await runEffect(store.deleteTenant(organizationId));

    expect(db.store.apple_business_manager).toHaveLength(0);
    expect(db.store.abm_device).toHaveLength(0);
  });

  it("upserts a chunk of devices and its checkpoint in one transaction", async () => {
    const db = makeDb();
    const store = makeAbmStore(db);
    const createdAt = new Date("2026-01-01T00:00:00.000Z");

    await runEffect(
      store.insertTenant(organizationId, { encryptedToken: "sealed", status: "active" }),
    );
    await runEffect(
      store.insertDevice(organizationId, {
        serial: "SERIAL-1",
        createdAt,
        model: "Old model",
        profileStatus: "unassigned",
      }),
    );

    await runEffect(
      store.writeDeviceChunk(
        organizationId,
        [
          {
            serial: "SERIAL-1",
            createdAt: new Date("2026-06-01T00:00:00.000Z"),
            model: "MacBook Pro",
            os: "macOS",
            profileStatus: "assigned",
            enrollmentState: "ASSIGNED",
          },
          {
            serial: "SERIAL-2",
            createdAt: new Date("2026-06-01T00:00:00.000Z"),
            model: "iPad",
            os: "iPadOS",
            profileStatus: "unassigned",
            enrollmentState: "UNASSIGNED",
          },
        ],
        { fingerprint: "fingerprint-1", completed: 1 },
      ),
    );

    expect(db.store.abm_device).toHaveLength(2);
    expect(db.store.abm_device[0]).toMatchObject({
      serial: "SERIAL-1",
      model: "MacBook Pro",
      os: "macOS",
      // MySQL keeps the original createdAt when the row already exists.
      createdAt,
    });
    expect(db.store.abm_device[1]).toMatchObject({ serial: "SERIAL-2", model: "iPad" });

    const tenant = await runEffect(store.loadTenant(organizationId));
    expect(tenant?.syncCheckpoint).toEqual({ fingerprint: "fingerprint-1", completed: 1 });
  });

  it("marks only this tenant's live devices as removed", async () => {
    const db = makeDb();
    const store = makeAbmStore(db);

    await runEffect(
      store.insertDevice(organizationId, {
        serial: "SERIAL-1",
        createdAt: new Date(),
        profileStatus: "assigned",
        enrollmentState: "ASSIGNED",
      }),
    );
    await runEffect(
      store.insertDevice(organizationId, {
        serial: "SERIAL-2",
        createdAt: new Date(),
        profileStatus: "removed",
        enrollmentState: "REMOVED",
      }),
    );
    await runEffect(
      store.insertDevice("org-2", {
        serial: "SERIAL-1",
        createdAt: new Date(),
        profileStatus: "assigned",
        enrollmentState: "ASSIGNED",
      }),
    );

    await runEffect(store.markDevicesRemoved(organizationId, ["SERIAL-1", "SERIAL-2"]));

    expect(
      db.store.abm_device.find(
        (row) => row.organizationId === organizationId && row.serial === "SERIAL-1",
      ),
    ).toMatchObject({
      enrollmentState: "REMOVED",
      profileStatus: "removed",
    });
    // Already-removed rows are not rewritten.
    expect(
      db.store.abm_device.find(
        (row) => row.organizationId === organizationId && row.serial === "SERIAL-2",
      )?.profileStatus,
    ).toBe("removed");
    expect(db.store.abm_device.find((row) => row.organizationId === "org-2")).toMatchObject({
      enrollmentState: "ASSIGNED",
    });
  });
});
