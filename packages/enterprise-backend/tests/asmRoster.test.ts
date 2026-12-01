import { describe, expect, it } from "vitest";
import { applyAsmRoster } from "../src/Apple/asmRoster.ts";
import { makeAsmStore } from "../src/Apple/asmStore.ts";
import { makeDb, runEffect } from "./helpers.js";

const organizationId = "org-1";
const now = new Date("2026-12-01T00:00:00.000Z");

const seedUser = (
  db: ReturnType<typeof makeDb>,
  input: {
    id: string;
    email: string;
    source: "manual" | "entra" | "google" | "scim" | "asm";
    externalId?: string | null;
    disabled?: boolean;
  },
) => {
  db.store.user.push({
    id: input.id,
    organizationId,
    name: input.id,
    email: input.email,
    externalId: input.externalId ?? null,
    source: input.source,
    disabled: input.disabled ?? false,
    createdAt: now,
    updatedAt: now,
  });
};

describe("ASM Drizzle store", () => {
  it("persists both credentials and scopes device rows to the tenant", async () => {
    const db = makeDb();
    const store = makeAsmStore(db);

    await runEffect(
      store.insertTenant(organizationId, {
        encryptedApiCredential: "sealed-api",
        encryptedRosterCredential: "sealed-roster",
        status: "active",
        rosterStatus: "active",
        appleOrgId: "asm-org-1",
      }),
    );

    expect(db.store.apple_school_manager[0]).toMatchObject({
      organizationId,
      encryptedApiCredential: "sealed-api",
      encryptedRosterCredential: "sealed-roster",
      status: "active",
      rosterStatus: "active",
      educationEnabled: false,
    });

    await runEffect(
      store.insertDevice("org-1", {
        serial: "SERIAL-1",
        createdAt: now,
        asmDeviceId: "SERIAL-1",
        deviceFamily: "iPad",
        enrollmentState: "ASSIGNED",
      }),
    );
    await runEffect(
      store.insertDevice("org-2", {
        serial: "SERIAL-2",
        createdAt: now,
        asmDeviceId: "SERIAL-2",
      }),
    );

    const listed = await runEffect(store.listDevices("org-1"));
    expect(listed.map((device) => device.serial)).toEqual(["SERIAL-1"]);

    await runEffect(store.deleteTenant("org-1"));
    expect(db.store.apple_school_manager).toHaveLength(0);
    expect(db.store.asm_device.map((device: { serial: string }) => device.serial)).toEqual([
      "SERIAL-2",
    ]);
  });
});

describe("ASM roster directory mapping", () => {
  it("adopts manual people, skips another provider's people, and reconciles classes", async () => {
    const db = makeDb();

    seedUser(db, { id: "manual-1", email: "ada@acme.test", source: "manual" });
    seedUser(db, {
      id: "entra-1",
      email: "grace@acme.test",
      source: "entra",
      externalId: "entra-grace",
    });

    const result = await runEffect(
      applyAsmRoster(db, organizationId, {
        users: [
          {
            externalId: "asm-ada",
            email: "ada@acme.test",
            name: "Ada Lovelace",
            roles: ["Student"],
            locationIds: [],
          },
          {
            externalId: "asm-grace",
            email: "grace@acme.test",
            name: "Grace Hopper",
            roles: ["Instructor"],
            locationIds: [],
          },
          {
            externalId: "asm-new",
            email: "new@acme.test",
            name: "New Person",
            roles: ["Staff"],
            locationIds: [],
          },
        ],
        classes: [
          {
            externalId: "asm-class-1",
            name: "Maths",
            membershipExternalIds: ["asm-ada", "asm-new", "asm-grace"],
          },
        ],
        skipped: 0,
        duplicates: 0,
      }),
    );

    expect(result.users).toBe(2);
    expect(result.classes).toBe(1);

    const ada = db.store.user.find((user: any) => user.email === "ada@acme.test");
    expect(ada).toMatchObject({ id: "manual-1", source: "asm", externalId: "asm-ada" });

    const grace = db.store.user.find((user: any) => user.email === "grace@acme.test");
    expect(grace).toMatchObject({ id: "entra-1", source: "entra", externalId: "entra-grace" });

    expect(db.store.user.find((user: any) => user.email === "new@acme.test")).toMatchObject({
      source: "asm",
    });

    const group = db.store.user_group.find(
      (candidate: any) => candidate.externalId === "asm-class-1",
    );
    expect(group).toMatchObject({ source: "asm", name: "Maths" });

    const memberEmails = db.store.user_group_member
      .filter((member: any) => member.groupId === group.id)
      .map((member: any) => db.store.user.find((user: any) => user.id === member.userId)?.email)
      .sort();
    expect(memberEmails).toEqual(["ada@acme.test", "new@acme.test"]);

    // A later listing that omits the class and the person is authoritative.
    await runEffect(
      applyAsmRoster(db, organizationId, {
        users: [
          {
            externalId: "asm-ada",
            email: "ada@acme.test",
            name: "Ada Lovelace",
            roles: ["Student"],
            locationIds: [],
          },
        ],
        classes: [],
        skipped: 0,
        duplicates: 0,
      }),
    );

    expect(db.store.user.find((user: any) => user.email === "new@acme.test")?.disabled).toBe(true);
    expect(
      db.store.user_group.find((candidate: any) => candidate.externalId === "asm-class-1"),
    ).toBeUndefined();
    expect(grace).toMatchObject({ source: "entra" });
  });

  it("links Shared iPad channels for display without verifying the person", async () => {
    const db = makeDb();

    db.store.device.push({
      id: "device-1",
      organizationId,
      proto: "apple",
      status: "enrolled",
      name: "iPad cart 1",
      enrolledAt: now,
      lastSeenAt: now,
    });
    db.store.device_apple_user.push(
      {
        deviceId: "device-1",
        userId: "ada@acme.test",
        identitySource: null,
        directoryUserId: null,
        identityVerifiedAt: null,
      },
      {
        deviceId: "device-1",
        userId: "existing@acme.test",
        identitySource: "manual",
        directoryUserId: "manual-existing",
        identityVerifiedAt: now,
      },
    );

    const result = await runEffect(
      applyAsmRoster(db, organizationId, {
        users: [
          {
            externalId: "asm-ada",
            email: "ada@acme.test",
            name: "Ada Lovelace",
            roles: ["Student"],
            locationIds: [],
          },
        ],
        classes: [],
        skipped: 0,
        duplicates: 0,
      }),
    );

    expect(result.boundChannels).toBe(1);

    const ada = db.store.user.find((user: any) => user.email === "ada@acme.test");
    const channel = db.store.device_apple_user.find(
      (candidate: any) => candidate.userId === "ada@acme.test",
    );
    expect(channel).toMatchObject({
      directoryUserId: ada.id,
      identitySource: "managed-apple-account",
      identityUpn: "ada@acme.test",
      identityVerifiedAt: null,
    });

    const existing = db.store.device_apple_user.find(
      (candidate: any) => candidate.userId === "existing@acme.test",
    );
    expect(existing).toMatchObject({
      directoryUserId: "manual-existing",
      identitySource: "manual",
    });
  });
});
