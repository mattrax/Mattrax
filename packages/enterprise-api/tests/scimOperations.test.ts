import { Cause, Effect, Exit } from "effect";
import type { HttpClient } from "effect/http";
import { describe, expect, it } from "vitest";
import { recorder } from "../../config/testing/recorder.ts";
import { ScimMembershipNotifier, makeScimOperations } from "@mattrax/enterprise-api";
import { applyAsmRoster } from "@mattrax/enterprise-backend";
import { makeDb, runEffect } from "./helpers.js";
import { HttpClientTest } from "./httpClient.js";

const runExitTest = <A, E, R>(effect: Effect.Effect<A, E, R>) =>
  Effect.runPromiseExit(effect.pipe(Effect.provide(HttpClientTest)) as Effect.Effect<A, E, never>);

const organizationId = "tenant-acme";

const makeNotifier = () =>
  recorder(
    (
      _db: unknown,
      _organizationId: string,
      _userIds: ReadonlyArray<string>,
      _deviceIds?: ReadonlyArray<string>,
    ) => Effect.void,
  );

const operations = (db: ReturnType<typeof makeDb>) => makeScimOperations(db);

const run = <A, E>(
  effect: Effect.Effect<A, E, HttpClient.HttpClient>,
  notifier?: ReturnType<typeof makeNotifier>,
) =>
  runEffect(
    (notifier ? effect.pipe(Effect.provideService(ScimMembershipNotifier, notifier)) : effect).pipe(
      Effect.provide(HttpClientTest),
    ),
  );

const fail = <A, E>(effect: Effect.Effect<A, E, HttpClient.HttpClient>) =>
  runEffect(Effect.flip(effect).pipe(Effect.provide(HttpClientTest)));

const createUser = async (db: ReturnType<typeof makeDb>, userName = "ada@example.com") => {
  const result = await run(operations(db).createUser({ organizationId, userName }));

  return result.user;
};

describe("ScimOperations users", () => {
  it("provisions a normalised directory person", async () => {
    const db = makeDb();

    const result = await run(
      operations(db).createUser({
        organizationId,
        userName: " Ada@Example.com ",
        externalId: " idp-1 ",
        name: { givenName: "Ada", familyName: "Lovelace" },
      }),
    );

    expect(result.created).toBe(true);
    expect(result.user).toMatchObject({
      organizationId,
      email: "ada@example.com",
      externalId: "idp-1",
      name: "Ada Lovelace",
      source: "scim",
      disabled: false,
    });
  });

  it("never rewrites an Entra-owned provider id or name", async () => {
    const db = makeDb();
    const timestamp = new Date("2026-12-02T00:00:00.000Z");

    db.store.user.push({
      id: "entra-1",
      organizationId,
      name: "Entra Ada",
      email: "ada@example.com",
      externalId: "entra-ada",
      source: "entra",
      disabled: false,
      createdAt: timestamp,
      updatedAt: timestamp,
    });

    const result = await run(
      operations(db).createUser({
        organizationId,
        userName: "ada@example.com",
        externalId: "scim-ada",
        name: { formatted: "SCIM Ada" },
      }),
    );

    expect(result.created).toBe(false);
    expect(db.store.user.find((user: any) => user.id === "entra-1")).toMatchObject({
      source: "entra",
      externalId: "entra-ada",
      name: "Entra Ada",
    });
  });

  it("keeps SCIM ownership when ASM runs after provisioning", async () => {
    const db = makeDb();
    const scim = await run(
      operations(db).createUser({
        organizationId,
        userName: "ada@example.com",
        externalId: "scim-ada",
      }),
    );

    await runEffect(
      applyAsmRoster(db, organizationId, {
        users: [
          {
            externalId: "asm-ada",
            email: "ada@example.com",
            name: "ASM Ada",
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

    expect(db.store.user.find((user: any) => user.id === scim.user.id)).toMatchObject({
      source: "scim",
      externalId: "scim-ada",
    });

    await runEffect(
      applyAsmRoster(db, organizationId, {
        users: [],
        classes: [],
        skipped: 0,
        duplicates: 0,
      }),
    );

    expect(db.store.user.find((user: any) => user.id === scim.user.id)).toMatchObject({
      source: "scim",
      disabled: false,
    });
  });

  it("takes SCIM ownership of an ASM row and protects it from ASM removal", async () => {
    const db = makeDb();

    await runEffect(
      applyAsmRoster(db, organizationId, {
        users: [
          {
            externalId: "asm-ada",
            email: "ada@example.com",
            name: "ASM Ada",
            roles: ["Student"],
            locationIds: [],
          },
        ],
        classes: [],
        skipped: 0,
        duplicates: 0,
      }),
    );

    const asmUser = db.store.user.find((user: any) => user.email === "ada@example.com");

    const scim = await run(
      operations(db).createUser({
        organizationId,
        userName: "ada@example.com",
        externalId: "scim-ada",
      }),
    );

    expect(scim.created).toBe(false);
    expect(db.store.user.find((user: any) => user.id === asmUser.id)).toMatchObject({
      source: "scim",
      externalId: "scim-ada",
    });

    await runEffect(
      applyAsmRoster(db, organizationId, {
        users: [],
        classes: [],
        skipped: 0,
        duplicates: 0,
      }),
    );

    expect(db.store.user.find((user: any) => user.id === asmUser.id)).toMatchObject({
      source: "scim",
      disabled: false,
    });
  });

  it("reuses the tenant row for a known external id", async () => {
    const db = makeDb();
    const ops = operations(db);

    const first = await run(
      ops.createUser({ organizationId, userName: "ada@example.com", externalId: "idp-1" }),
    );
    const second = await run(
      ops.createUser({
        organizationId,
        userName: "other@example.com",
        externalId: "idp-1",
        name: { formatted: "Ada Lovelace" },
      }),
    );

    expect(second.created).toBe(false);
    expect(second.user.id).toBe(first.user.id);
    expect(second.user.email).toBe("ada@example.com");
    expect(second.user.name).toBe("Ada Lovelace");
    expect(db.store.user).toHaveLength(1);
  });

  it("rejects a userName that is not an email address", async () => {
    const db = makeDb();

    const error = await fail(operations(db).createUser({ organizationId, userName: "ada" }));

    expect(error).toMatchObject({
      _tag: "ScimOperationError",
      status: 400,
      detail: "userName must be an email address",
    });
    expect(db.store.user).toEqual([]);
  });

  it("scopes reads to the tenant", async () => {
    const db = makeDb();
    const ops = operations(db);

    const other = await run(
      ops.createUser({ organizationId: "tenant-beta", userName: "bob@example.com" }),
    );

    expect(await run(ops.getUser({ organizationId, userId: other.user.id }))).toBeNull();
    expect(await run(ops.listUsers({ organizationId }))).toEqual({ items: [], total: 0 });
    expect(await run(ops.listUsers({ organizationId: "tenant-beta" }))).toMatchObject({
      total: 1,
      items: [{ organizationId: "tenant-beta" }],
    });
  });

  it("applies typed user patch instructions", async () => {
    const db = makeDb();
    const ops = operations(db);
    const user = await createUser(db);

    const updated = await run(
      ops.patchUser({
        organizationId,
        userId: user.id,
        operations: [
          { type: "name", name: "  Ada Lovelace " },
          { type: "userName", userName: " ADA@Example.com " },
          { type: "active", active: false },
        ],
      }),
    );

    expect(updated).toMatchObject({
      name: "Ada Lovelace",
      email: "ada@example.com",
      disabled: true,
    });
  });

  it("removes group membership when an account is disabled", async () => {
    const db = makeDb();
    const ops = operations(db);
    const user = await createUser(db);
    const group = await run(
      ops.createGroup({
        organizationId,
        displayName: "Staff",
        members: [{ value: user.id }],
      }),
    );
    const notifier = makeNotifier();

    const updated = await run(
      ops.patchUser({
        organizationId,
        userId: user.id,
        operations: [{ type: "active", active: false }],
      }),
      notifier,
    );

    expect(updated.disabled).toBe(true);
    expect(db.store.user_group_member).toEqual([]);
    expect(notifier.calls).toHaveLength(1);
    expect(notifier.mock.calls[0]?.[2]).toEqual([user.id]);
    expect(group.members).toHaveLength(1);
  });

  it("reports a userName conflict without changing the user", async () => {
    const db = makeDb();
    const ops = operations(db);
    const first = await createUser(db, "ada@example.com");
    const second = await createUser(db, "bob@example.com");

    const error = await fail(
      ops.patchUser({
        organizationId,
        userId: first.id,
        operations: [{ type: "userName", userName: second.email }],
      }),
    );

    expect(error).toMatchObject({
      _tag: "ScimOperationError",
      status: 409,
      detail: "userName is already in use",
      scimType: "uniqueness",
    });
    expect(db.store.user.find((row: any) => row.id === first.id)?.email).toBe("ada@example.com");
  });

  it("rolls back earlier instructions when a userName conflicts", async () => {
    const db = makeDb();
    const ops = operations(db);
    const first = await createUser(db, "ada@example.com");
    await createUser(db, "bob@example.com");

    const error = await fail(
      ops.patchUser({
        organizationId,
        userId: first.id,
        operations: [
          { type: "name", name: "Should not persist" },
          { type: "userName", userName: "bob@example.com" },
        ],
      }),
    );

    expect(error).toMatchObject({
      _tag: "ScimOperationError",
      status: 409,
      scimType: "uniqueness",
    });
    expect(db.store.user.find((row: any) => row.id === first.id)).toMatchObject({
      name: "ada@example.com",
      email: "ada@example.com",
    });
  });

  it("reports a missing user when patching", async () => {
    const db = makeDb();

    const error = await fail(
      operations(db).patchUser({
        organizationId,
        userId: "missing-user",
        operations: [],
      }),
    );

    expect(error).toMatchObject({
      _tag: "ScimOperationError",
      status: 404,
      detail: "User not found",
    });
  });

  it("reports a missing user when deleting", async () => {
    const db = makeDb();

    const error = await fail(operations(db).deleteUser({ organizationId, userId: "missing-user" }));

    expect(error).toMatchObject({
      _tag: "ScimOperationError",
      status: 404,
      detail: "User not found",
    });
  });

  it("queues an Apple user licence for release when the person is deleted", async () => {
    const db = makeDb();
    const ops = operations(db);
    const user = await createUser(db);

    db.store.user_vpp_assignment.push({
      organizationId,
      userId: user.id,
      adamId: "361309726",
      clientUserId: "ada@example.com",
      state: "assigned",
      eventId: null,
      lastError: null,
      createdAt: new Date(0),
      updatedAt: new Date(0),
    });

    await run(ops.deleteUser({ organizationId, userId: user.id }));

    expect(db.store.user).toEqual([]);
    expect(db.store.user_vpp_seat_release).toEqual([
      expect.objectContaining({
        organizationId,
        userId: user.id,
        adamId: "361309726",
        clientUserId: "ada@example.com",
        state: "assigned",
        reason: "user-deleted",
        releasedAt: null,
      }),
    ]);
  });

  it("reports devices that were linked before deletion", async () => {
    const db = makeDb();
    const ops = operations(db);
    const user = await createUser(db);
    const notifier = makeNotifier();

    db.store.device_user.push({
      organizationId,
      deviceId: "device-1",
      userId: user.id,
      source: "directory",
      createdAt: new Date(0),
    });

    await run(ops.deleteUser({ organizationId, userId: user.id }), notifier);

    expect(db.store.user).toEqual([]);
    expect(notifier.calls).toHaveLength(1);
    expect(notifier.mock.calls[0]?.[2]).toEqual([user.id]);
    expect(notifier.mock.calls[0]?.[3]).toEqual(["device-1"]);
  });
});

describe("ScimOperations error contract", () => {
  it("surfaces injected storage failures as typed infrastructure failures", async () => {
    const db = makeDb();
    db.failNextWrite("insert", "user");

    const exit = await runExitTest(
      operations(db).createUser({ organizationId, userName: "ada@example.com" }),
    );

    expect(Exit.isFailure(exit)).toBe(true);

    if (Exit.isFailure(exit)) {
      expect(exit.cause.reasons.some(Cause.isDieReason)).toBe(false);

      const failure = exit.cause.reasons.find(Cause.isFailReason);

      expect(failure?.error).toMatchObject({ _tag: "ScimInfrastructureError" });
    }

    expect(db.store.user).toEqual([]);
  });
});

describe("ScimOperations groups", () => {
  it("creates a group with only tenant members", async () => {
    const db = makeDb();
    const ops = operations(db);
    const user = await createUser(db);
    const notifier = makeNotifier();

    const created = await run(
      ops.createGroup({
        organizationId,
        displayName: " Staff ",
        members: [{ value: user.id }, { value: "missing-user" }],
      }),
      notifier,
    );

    expect(created.group.name).toBe("Staff");
    expect(created.members.map((member) => member.userId)).toEqual([user.id]);
    expect(notifier.mock.calls[0]?.[2]).toEqual([user.id]);
  });

  it("rejects a group without a display name", async () => {
    const db = makeDb();

    const error = await fail(operations(db).createGroup({ organizationId, displayName: "   " }));

    expect(error).toMatchObject({
      _tag: "ScimOperationError",
      status: 400,
      detail: "displayName is required",
    });
    expect(db.store.user_group).toEqual([]);
  });

  it("adds, replaces and removes members and reports the group", async () => {
    const db = makeDb();
    const ops = operations(db);
    const first = await createUser(db, "ada@example.com");
    const second = await createUser(db, "bob@example.com");
    const created = await run(ops.createGroup({ organizationId, displayName: "Staff" }));

    const added = await run(
      ops.patchGroup({
        organizationId,
        groupId: created.group.id,
        operations: [{ op: "add", members: [{ value: first.id }] }],
      }),
    );
    expect(added.members.map((member) => member.userId)).toEqual([first.id]);

    const replaced = await run(
      ops.patchGroup({
        organizationId,
        groupId: created.group.id,
        operations: [{ op: "replace", members: [{ value: second.id }] }],
      }),
    );
    expect(replaced.members.map((member) => member.userId)).toEqual([second.id]);

    const removed = await run(
      ops.patchGroup({
        organizationId,
        groupId: created.group.id,
        operations: [{ op: "remove", members: [{ value: second.id }] }],
      }),
    );
    expect(removed.members).toEqual([]);

    const listed = (await run(ops.listGroups({ organizationId }))).items;
    expect(listed).toHaveLength(1);
    expect(listed[0]?.group.id).toBe(created.group.id);
  });

  it("scopes group reads and patches to the tenant", async () => {
    const db = makeDb();
    const ops = operations(db);
    const created = await run(
      ops.createGroup({ organizationId: "tenant-beta", displayName: "Beta staff" }),
    );

    expect(await run(ops.getGroup({ organizationId, groupId: created.group.id }))).toBeNull();
    expect(await run(ops.listGroups({ organizationId }))).toEqual({ items: [], total: 0 });

    const error = await fail(
      ops.patchGroup({
        organizationId,
        groupId: created.group.id,
        operations: [{ op: "replace", members: [] }],
      }),
    );
    expect(error).toMatchObject({ status: 404, detail: "Group not found" });
  });

  it("deletes a group and reports its members", async () => {
    const db = makeDb();
    const ops = operations(db);
    const user = await createUser(db);
    const created = await run(
      ops.createGroup({
        organizationId,
        displayName: "Staff",
        members: [{ value: user.id }],
      }),
    );
    const notifier = makeNotifier();

    await run(ops.deleteGroup({ organizationId, groupId: created.group.id }), notifier);

    expect(db.store.user_group).toEqual([]);
    expect(notifier.mock.calls[0]?.[2]).toEqual([user.id]);
  });

  it("treats deleting an unknown group as successful", async () => {
    const db = makeDb();

    await expect(
      run(operations(db).deleteGroup({ organizationId, groupId: "missing-group" })),
    ).resolves.toBeUndefined();
  });
});
