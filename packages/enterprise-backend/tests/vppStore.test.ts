import { describe, expect, it } from "vitest";
import { makeVppStore } from "../src/Apple/vppStore.ts";
import { makeDb, runEffect } from "./helpers.js";

const organizationId = "org-1";

const catalogueEntry = (overrides: { name?: string; storeId?: string } = {}) => ({
  name: overrides.name ?? "Pages",
  bundleId: "com.apple.Pages",
  storeId: overrides.storeId ?? "361309726",
  platform: "apple" as const,
  source: "store" as const,
  version: null,
  manifestUrl: null,
  fileName: null,
  contentType: null,
  size: null,
  sha256: null,
  r2Key: null,
  notes: "Synced from Apple Apps and Books",
});

describe("Apps and Books Drizzle store", () => {
  it("persists the token and reports every tenant for the scheduled sync", async () => {
    const db = makeDb();
    const store = makeVppStore(db);

    await runEffect(
      store.insertTenant(organizationId, {
        encryptedToken: "sealed",
        appleOrgId: "ORG12345",
        status: "active",
      }),
    );

    expect(db.store.vpp_token[0]).toMatchObject({
      organizationId,
      encryptedToken: "sealed",
      status: "active",
      appleOrgId: "ORG12345",
    });

    expect(await runEffect(store.listTenants())).toHaveLength(1);

    await runEffect(store.updateTenant(organizationId, { status: "error", lastError: "bad" }));
    expect(db.store.vpp_token[0]).toMatchObject({ status: "error", lastError: "bad" });
  });

  it("creates and updates the purchased-app catalogue entry", async () => {
    const db = makeDb();
    const store = makeVppStore(db);

    await runEffect(store.insertCatalogue(organizationId, catalogueEntry()));

    const [application] = db.store.application;
    expect(application).toMatchObject({
      organizationId,
      name: "Pages",
      bundleId: "com.apple.Pages",
      storeId: "361309726",
      platform: "apple",
      source: "store",
      notes: "Synced from Apple Apps and Books",
    });

    const [entry] = await runEffect(store.listCatalogue(organizationId));
    expect(entry).toMatchObject({ name: "Pages", storeId: "361309726" });

    await runEffect(store.updateCatalogue(organizationId, application.id, { name: "Pages 2" }));

    expect(db.store.application).toHaveLength(1);
    expect(db.store.application[0]).toMatchObject({ name: "Pages 2" });
  });

  it("does not update another tenant's catalogue or assignment", async () => {
    const db = makeDb();
    const store = makeVppStore(db);
    const createdAt = new Date("2026-01-01T00:00:00.000Z");

    await runEffect(store.insertCatalogue("org-1", catalogueEntry({ name: "Pages 1" })));
    await runEffect(store.insertCatalogue("org-2", catalogueEntry({ name: "Pages 2" })));
    await runEffect(
      store.insertAssignment("org-1", {
        deviceId: "device-1",
        adamId: "361309726",
        serial: "SERIAL-1",
        state: "assigned",
        createdAt,
      }),
    );
    await runEffect(
      store.insertAssignment("org-2", {
        deviceId: "device-1",
        adamId: "361309726",
        serial: "SERIAL-1",
        state: "assigned",
        createdAt,
      }),
    );

    const [first, second] = db.store.application;
    const [firstAssignment, secondAssignment] = db.store.device_vpp_assignment;

    await runEffect(store.updateCatalogue("org-1", first.id, { name: "Pages 1 updated" }));
    await runEffect(store.updateAssignment("org-1", "device-1", "361309726", { state: "revoked" }));

    expect(db.store.application[1]).toMatchObject({ id: second.id, name: "Pages 2" });
    expect(db.store.device_vpp_assignment[1]).toMatchObject({
      organizationId: "org-2",
      state: "assigned",
    });
    expect(firstAssignment).not.toBe(secondAssignment);
  });

  it("persists licence pools and assignments, then clears the tenant", async () => {
    const db = makeDb();
    const store = makeVppStore(db);
    const createdAt = new Date("2026-01-01T00:00:00.000Z");

    db.store.device.push({ id: "device-1", organizationId, serial: "SERIAL-1" });

    await runEffect(
      store.insertAsset(organizationId, {
        adamId: "361309726",
        createdAt,
        name: "Pages",
        bundleId: "com.apple.Pages",
        totalLicenses: 5,
        availableLicenses: 5,
        assignedLicenses: 0,
        retiredLicenses: 0,
        pricingParam: "STDQ",
        deviceAssignable: true,
        revocable: true,
        productType: "App",
        supportedPlatforms: ["iOS", "macOS"],
      }),
    );

    expect(db.store.vpp_asset[0]).toMatchObject({
      organizationId,
      adamId: "361309726",
      name: "Pages",
      totalLicenses: 5,
      availableLicenses: 5,
    });

    const asset = await runEffect(store.findAsset(organizationId, "361309726"));
    expect(asset).toMatchObject({ name: "Pages", pricingParam: "STDQ" });

    await runEffect(
      store.updateAsset(organizationId, "361309726", {
        availableLicenses: 4,
        assignedLicenses: 1,
      }),
    );
    expect(db.store.vpp_asset[0]).toMatchObject({ availableLicenses: 4, assignedLicenses: 1 });

    expect(await runEffect(store.findDevice(organizationId, "device-1"))).toMatchObject({
      id: "device-1",
      serial: "SERIAL-1",
    });

    await runEffect(
      store.insertAssignment(organizationId, {
        deviceId: "device-1",
        adamId: "361309726",
        serial: "SERIAL-1",
        pricingParam: "STDQ",
        state: "assigned",
        eventId: "event-1",
        createdAt,
      }),
    );

    expect(db.store.device_vpp_assignment[0]).toMatchObject({
      organizationId,
      deviceId: "device-1",
      adamId: "361309726",
      state: "assigned",
      eventId: "event-1",
    });

    const assignment = await runEffect(
      store.findAssignment(organizationId, "device-1", "361309726"),
    );
    expect(assignment).toMatchObject({ state: "assigned" });

    await runEffect(
      store.updateAssignment(organizationId, "device-1", "361309726", {
        state: "revoked",
        eventId: "event-2",
      }),
    );
    expect(db.store.device_vpp_assignment[0]).toMatchObject({
      state: "revoked",
      eventId: "event-2",
    });

    await runEffect(
      store.insertTenant(organizationId, { encryptedToken: "sealed", status: "active" }),
    );
    await runEffect(store.deleteTenant(organizationId));

    expect(db.store.vpp_token).toHaveLength(0);
    expect(db.store.device_vpp_assignment).toHaveLength(0);
    expect(db.store.vpp_asset).toHaveLength(0);
  });
});
