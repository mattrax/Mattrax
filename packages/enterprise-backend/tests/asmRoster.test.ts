import { describe, expect, it } from "vitest";
import { applyUserPage } from "@mattrax/directory-sync";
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

const memberEmails = (db: ReturnType<typeof makeDb>, groupId: string) =>
  db.store.user_group_member
    .filter((member: any) => member.groupId === groupId)
    .map((member: any) => db.store.user.find((user: any) => user.id === member.userId)?.email)
    .sort();

describe("ASM roster directory mapping", () => {
  it("never takes ownership from a higher-precedence source but adds class membership", async () => {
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

    expect(result.users).toBe(1);
    expect(result.classes).toBe(1);

    const ada = db.store.user.find((user: any) => user.email === "ada@acme.test");
    expect(ada).toMatchObject({ id: "manual-1", source: "manual", externalId: null });

    const grace = db.store.user.find((user: any) => user.email === "grace@acme.test");
    expect(grace).toMatchObject({ id: "entra-1", source: "entra", externalId: "entra-grace" });

    expect(db.store.user.find((user: any) => user.email === "new@acme.test")).toMatchObject({
      source: "asm",
    });

    const group = db.store.user_group.find(
      (candidate: any) => candidate.externalId === "asm-class-1",
    );
    expect(group).toMatchObject({ source: "asm", name: "Maths" });

    // Class membership is additive even when the person is owned elsewhere.
    expect(memberEmails(db, group.id)).toEqual([
      "ada@acme.test",
      "grace@acme.test",
      "new@acme.test",
    ]);

    // A later listing that omits the class and the person is authoritative for
    // ASM's own rows: the person is disabled, ASM memberships go, but the class
    // row and its non-ASM members survive.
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
    ).toMatchObject({ source: "asm" });
    expect(memberEmails(db, group.id)).toEqual(["ada@acme.test", "grace@acme.test"]);
    expect(grace).toMatchObject({ source: "entra" });
  });

  it("lets Entra take ownership when the roster ran first, preserving ASM classes", async () => {
    const db = makeDb();

    await runEffect(
      applyAsmRoster(db, organizationId, {
        users: [
          {
            externalId: "asm-ada",
            email: "ada@acme.test",
            name: "Ada from ASM",
            roles: ["Student"],
            locationIds: [],
          },
        ],
        classes: [
          {
            externalId: "asm-class-1",
            name: "Maths",
            membershipExternalIds: ["asm-ada"],
          },
        ],
        skipped: 0,
        duplicates: 0,
      }),
    );

    const asmUser = db.store.user.find((user: any) => user.email === "ada@acme.test");
    expect(asmUser).toMatchObject({ source: "asm", externalId: "asm-ada" });

    await runEffect(
      applyUserPage(
        db,
        [
          {
            externalId: "entra-ada",
            email: "ada@acme.test",
            name: "Ada from Entra",
          },
        ],
        {
          organizationId,
          source: "entra",
          seenExternalIds: new Set(),
          changedUserIds: new Set(),
          at: now,
        },
      ),
    );

    const owned = db.store.user.find((user: any) => user.email === "ada@acme.test");
    expect(owned).toMatchObject({
      id: asmUser.id,
      source: "entra",
      externalId: "entra-ada",
      name: "Ada from Entra",
    });

    const group = db.store.user_group.find(
      (candidate: any) => candidate.externalId === "asm-class-1",
    );
    expect(memberEmails(db, group.id)).toEqual(["ada@acme.test"]);
  });

  it("keeps a vanished ASM person that still owns a device or policy", async () => {
    const db = makeDb();

    seedUser(db, {
      id: "asm-linked",
      email: "linked@acme.test",
      source: "asm",
      externalId: "asm-linked",
    });
    seedUser(db, {
      id: "asm-policied",
      email: "policied@acme.test",
      source: "asm",
      externalId: "asm-policied",
    });
    seedUser(db, {
      id: "asm-gone",
      email: "gone@acme.test",
      source: "asm",
      externalId: "asm-gone",
    });

    db.store.device_user.push({
      organizationId,
      deviceId: "device-1",
      userId: "asm-linked",
      source: "manual",
      createdAt: now,
    });
    seedUser(db, {
      id: "asm-byod",
      email: "byod@acme.test",
      source: "asm",
      externalId: "asm-byod",
    });
    seedUser(db, {
      id: "asm-apple-user",
      email: "apple-user@acme.test",
      source: "asm",
      externalId: "asm-apple-user",
    });
    seedUser(db, {
      id: "asm-vpp",
      email: "vpp@acme.test",
      source: "asm",
      externalId: "asm-vpp",
    });
    seedUser(db, {
      id: "entra-owned",
      email: "entra-owned@acme.test",
      source: "entra",
      externalId: "entra-owned",
    });

    db.store.device_user.push({
      organizationId,
      deviceId: "device-1",
      userId: "asm-linked",
      source: "manual",
      createdAt: now,
    });
    db.store.device_apple_user.push({
      deviceId: "device-1",
      userId: "apple-user@acme.test",
      directoryUserId: "asm-apple-user",
      identitySource: "managed-apple-account",
      identityVerifiedAt: null,
    });
    db.store.apple_byod_enrollment.push({
      id: "byod-1",
      organizationId,
      directoryUserId: "asm-byod",
    });
    db.store.user_vpp_assignment.push({
      organizationId,
      userId: "asm-vpp",
      adamId: "123",
      state: "assigned",
    });
    db.store.user_policy.push({
      organizationId,
      userId: "asm-policied",
      policyId: "policy-1",
      mode: "include",
      createdAt: now,
    });

    await runEffect(
      applyAsmRoster(db, organizationId, {
        users: [],
        classes: [],
        skipped: 0,
        duplicates: 0,
      }),
    );

    expect(db.store.user.find((user: any) => user.id === "asm-linked")?.disabled).toBe(false);
    expect(db.store.user.find((user: any) => user.id === "asm-policied")?.disabled).toBe(false);
    expect(db.store.user.find((user: any) => user.id === "asm-byod")?.disabled).toBe(false);
    expect(db.store.user.find((user: any) => user.id === "asm-apple-user")?.disabled).toBe(false);
    expect(db.store.user.find((user: any) => user.id === "asm-vpp")?.disabled).toBe(false);
    expect(db.store.user.find((user: any) => user.id === "entra-owned")?.disabled).toBe(false);
    expect(db.store.user.find((user: any) => user.id === "asm-gone")?.disabled).toBe(true);

    const again = await runEffect(
      applyAsmRoster(db, organizationId, {
        users: [],
        classes: [],
        skipped: 0,
        duplicates: 0,
      }),
    );
    expect(again.changedUsers).toBe(0);
  });

  it("applies the full precedence matrix without ASM taking a row", async () => {
    const db = makeDb();

    for (const source of ["entra", "scim", "google", "manual"] as const)
      seedUser(db, {
        id: `${source}-1`,
        email: `${source}@acme.test`,
        source,
        externalId: `${source}-external`,
      });

    await runEffect(
      applyAsmRoster(db, organizationId, {
        users: (["entra", "scim", "google", "manual"] as const).map((source) => ({
          externalId: `asm-${source}`,
          email: `${source}@acme.test`,
          name: `ASM ${source}`,
          roles: [],
          locationIds: [],
        })),
        classes: [
          {
            externalId: "asm-class-1",
            name: "Everyone",
            membershipExternalIds: ["asm-entra", "asm-scim", "asm-google", "asm-manual"],
          },
        ],
        skipped: 0,
        duplicates: 0,
      }),
    );

    for (const source of ["entra", "scim", "google", "manual"] as const)
      expect(db.store.user.find((user: any) => user.email === `${source}@acme.test`)).toMatchObject({
        source,
        externalId: `${source}-external`,
      });

    const group = db.store.user_group.find(
      (candidate: any) => candidate.externalId === "asm-class-1",
    );
    expect(memberEmails(db, group.id)).toEqual([
      "entra@acme.test",
      "google@acme.test",
      "manual@acme.test",
      "scim@acme.test",
    ]);

    // Higher provider sources still adopt lower ones when they run later.
    for (const [source, lower, email] of [
      ["google", "asm", "asm-person@acme.test"],
      ["entra", "google", "google-person@acme.test"],
      ["entra", "manual", "manual-person@acme.test"],
    ] as const) {
      seedUser(db, {
        id: `${lower}-${email}`,
        email,
        source: lower,
        externalId: `${lower}-id`,
      });
      await runEffect(
        applyUserPage(
          db,
          [{ externalId: `${source}-id-${email}`, email, name: `${source} name` }],
          {
            organizationId,
            source,
            seenExternalIds: new Set(),
            changedUserIds: new Set(),
            at: now,
          },
        ),
      );
      expect(db.store.user.find((user: any) => user.email === email)).toMatchObject({
        source,
        externalId: `${source}-id-${email}`,
      });
    }
  });

  it("shrinks membership of a class that still exists", async () => {
    const db = makeDb();

    const roster = (members: string[]) => ({
      users: [
        {
          externalId: "asm-a",
          email: "a@acme.test",
          name: "A",
          roles: [],
          locationIds: [],
        },
        {
          externalId: "asm-b",
          email: "b@acme.test",
          name: "B",
          roles: [],
          locationIds: [],
        },
      ],
      classes: [
        {
          externalId: "asm-class-1",
          name: "Maths",
          membershipExternalIds: members,
        },
      ],
      skipped: 0,
      duplicates: 0,
    });

    await runEffect(applyAsmRoster(db, organizationId, roster(["asm-a", "asm-b"])));

    const group = db.store.user_group.find(
      (candidate: any) => candidate.externalId === "asm-class-1",
    );
    seedUser(db, { id: "manual-member", email: "manual@acme.test", source: "manual" });
    db.store.user_group_member.push({ groupId: group.id, userId: "manual-member" });

    await runEffect(applyAsmRoster(db, organizationId, roster(["asm-a"])));

    expect(memberEmails(db, group.id)).toEqual(["a@acme.test", "manual@acme.test"]);
    expect(db.store.user.find((user: any) => user.email === "b@acme.test")?.disabled).toBe(false);
    expect(
      db.store.user_group.find((candidate: any) => candidate.externalId === "asm-class-1"),
    ).toMatchObject({ source: "asm" });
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
