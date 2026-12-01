import { getTableName } from "drizzle-orm";
import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import { applyGroupPage, applyUserPage, syncDirectory } from "@mattrax/directory-sync";
import type {
  DirectoryGroupRecord,
  DirectoryUserDirectory,
  DirectoryUserRecord,
} from "@mattrax/directory-sync";
import { makeDb, runEffect } from "./helpers.js";

/**
 * Directory reconciliation reads a page's rows in bulk and diffs them in
 * memory. These cases run the page functions against the in-memory store and
 * count statements, so a regression back to one query per row fails loudly
 * instead of only showing up in production latency.
 */

const organizationId = "org-1";

type Counts = Record<string, number>;

/** Count writes per table by wrapping the injected database's builders. */
const countingDb = () => {
  const db = makeDb();
  const counts: Counts = {};

  const record = (key: string) => {
    counts[key] = (counts[key] ?? 0) + 1;
  };

  const insert = db.insert.bind(db);
  const update = db.update.bind(db);
  const remove = db.delete.bind(db);

  const tableName = (table: unknown) => getTableName(table as never);

  db.insert = ((table: never) => {
    record(`insert:${tableName(table)}`);

    return insert(table);
  }) as typeof db.insert;
  db.update = ((table: never) => {
    record(`update:${tableName(table)}`);

    return update(table);
  }) as typeof db.update;
  db.delete = ((table: never) => {
    record(`delete:${tableName(table)}`);

    return remove(table);
  }) as typeof db.delete;

  return { db, counts };
};

const userRecords = (count: number): DirectoryUserRecord[] =>
  Array.from({ length: count }, (_, index) => ({
    externalId: `idp-${index}`,
    email: `person${index}@example.com`,
    name: `Person ${index}`,
  }));

const applyUsers = (
  db: ReturnType<typeof makeDb>,
  users: ReadonlyArray<DirectoryUserRecord>,
  changedUserIds = new Set<string>(),
) =>
  runEffect(
    applyUserPage(db, users, {
      organizationId,
      source: "google",
      seenExternalIds: new Set<string>(),
      changedUserIds,
    }),
  );

const applyGroups = (
  db: ReturnType<typeof makeDb>,
  groups: ReadonlyArray<DirectoryGroupRecord>,
  options: { authoritative?: boolean; changedUserIds?: Set<string> } = {},
) =>
  runEffect(
    applyGroupPage(db, groups, {
      organizationId,
      source: "google",
      seenExternalIds: new Set<string>(),
      changedUserIds: options.changedUserIds ?? new Set<string>(),
      ...(options.authoritative === undefined ? {} : { authoritative: options.authoritative }),
    }),
  );

describe("directory page batching", () => {
  it("inserts a large user page in bounded chunks with one lookup", async () => {
    const { db, counts } = countingDb();

    await applyUsers(db, userRecords(450));

    expect(db.store.user).toHaveLength(450);
    expect(counts["insert:user"]).toBe(3);
    expect(counts["update:user"] ?? 0).toBe(0);
  });

  it("updates a large user page in one chunked write, not one per row", async () => {
    const { db, counts } = countingDb();

    await applyUsers(db, userRecords(450));
    counts["insert:user"] = 0;

    const renames = userRecords(450).map((user) => ({
      ...user,
      name: `${user.name} (renamed)`,
    }));

    await applyUsers(db, renames);

    expect(counts["insert:user"]).toBe(3);
    expect(counts["update:user"] ?? 0).toBe(0);
    expect(db.store.user.every((row) => String(row.name).endsWith("(renamed)"))).toBe(true);
  });

  it("applies a changed address by id without touching another person", async () => {
    const { db } = countingDb();

    await applyUsers(db, userRecords(2));

    const [first, second] = db.store.user;

    await applyUsers(db, [
      {
        externalId: first.externalId,
        email: "renamed@example.com",
        name: first.name,
      },
      { externalId: second.externalId, email: second.email, name: second.name },
    ]);

    expect(db.store.user).toHaveLength(2);
    expect(db.store.user.find((row) => row.id === first.id)).toMatchObject({
      email: "renamed@example.com",
    });
    expect(db.store.user.find((row) => row.id === second.id)).toMatchObject({
      email: second.email,
    });
  });

  it("merges duplicate people on a page instead of failing the unique key", async () => {
    const { db } = countingDb();

    await applyUsers(db, [
      { externalId: "idp-1", email: "dup@example.com", name: "First" },
      { externalId: "idp-1", email: "dup@example.com", name: "Second" },
      // A second identity claiming the same address cannot own the row; the
      // first identity wins instead of inserting a duplicate.
      { externalId: "idp-2", email: "DUP@example.com", name: "Conflicting" },
    ]);

    expect(db.store.user).toHaveLength(1);
    expect(db.store.user[0]).toMatchObject({ externalId: "idp-1", name: "Second" });
  });

  it("keeps the first address when a repeated identity's address is contested", async () => {
    const { db } = countingDb();

    await applyUsers(db, [
      { externalId: "idp-1", email: "a@example.com", name: "Ada" },
      { externalId: "idp-2", email: "b@example.com", name: "Bob" },
      { externalId: "idp-1", email: "b@example.com", name: "Ada L" },
    ]);

    expect(db.store.user).toHaveLength(2);
    expect(db.store.user.find((row) => row.externalId === "idp-1")).toMatchObject({
      email: "a@example.com",
      name: "Ada L",
    });
    expect(db.store.user.find((row) => row.externalId === "idp-2")).toMatchObject({
      email: "b@example.com",
    });
  });

  it("does not disable an identity whose contested address was dropped", async () => {
    const db = makeDb();

    db.store.user.push(
      {
        id: "user-1",
        organizationId,
        name: "Ada",
        email: "a@example.com",
        externalId: "idp-1",
        source: "google",
        disabled: false,
        createdAt: new Date(0),
        updatedAt: new Date(0),
      },
      {
        id: "user-2",
        organizationId,
        name: "Bob",
        email: "b@example.com",
        externalId: "idp-2",
        source: "google",
        disabled: false,
        createdAt: new Date(0),
        updatedAt: new Date(0),
      },
    );

    const directory: DirectoryUserDirectory = {
      provider: {
        id: "google",
        label: "Google Workspace",
        shortLabel: "Google",
        capabilities: {
          users: true,
          groups: false,
          ssoSignIn: false,
          deepLink: false,
          incremental: false,
        },
        userSource: "google",
        groupSource: "google",
        adminDirectoryUrl: "https://admin.google.com",
        deepLink: () => null,
        credentials: "tenant",
      },
      discoverUsers: () =>
        Effect.succeed({
          users: [
            // The first identity takes the contested address; the second record
            // is dropped from the write set but still appeared in the listing.
            { externalId: "idp-1", email: "shared@example.com", name: "Ada" },
            { externalId: "idp-2", email: "SHARED@example.com", name: "Bob" },
          ],
          authoritative: true,
        }),
      discoverGroups: () => Effect.succeed({ groups: [], authoritative: true }),
      resolveProfile: () => Effect.succeed(null),
      validate: () => Effect.succeed({ ok: true }),
    };

    await runEffect(syncDirectory({ db, organizationId, directory }));

    // A person the provider listed must not be disabled because their address
    // collided with another record on the same page.
    expect(db.store.user.find((row) => row.externalId === "idp-2")).toMatchObject({
      disabled: false,
      email: "b@example.com",
    });
  });

  it("applies an add and a removal for the same person as membership either way round", async () => {
    const db = makeDb();

    await applyUsers(db, userRecords(1));

    const add = { externalId: "idp-0" };
    const remove = { externalId: "idp-0", removed: true };

    await applyGroups(
      db,
      [{ externalId: "group-1", name: "Add then remove", members: [add, remove] }],
      { authoritative: true },
    );
    await applyGroups(
      db,
      [{ externalId: "group-2", name: "Remove then add", members: [remove, add] }],
      { authoritative: true },
    );

    expect(db.store.user_group_member).toHaveLength(2);
  });

  it("drops a disabled person's memberships with one delete for the page", async () => {
    const db = makeDb({
      ["user_group"]: [
        { id: "group-1", organizationId, name: "One", source: "google" },
        { id: "group-2", organizationId, name: "Two", source: "google" },
      ],
    });

    await applyUsers(db, userRecords(2));

    const [first, second] = db.store.user;
    db.store.user_group_member.push(
      { groupId: "group-1", userId: first.id },
      { groupId: "group-2", userId: first.id },
      { groupId: "group-1", userId: second.id },
    );

    const changed = new Set<string>();

    await applyUsers(
      db,
      [
        { externalId: first.externalId, email: first.email, name: first.name, disabled: true },
        { externalId: second.externalId, email: second.email, name: second.name },
      ],
      changed,
    );

    expect(db.store.user.find((row) => row.id === first.id)).toMatchObject({ disabled: true });
    expect(db.store.user_group_member).toEqual([{ groupId: "group-1", userId: second.id }]);
    expect([...changed]).toEqual([first.id]);
  });

  it("links a large group in bounded chunks with one read per table", async () => {
    const { db, counts } = countingDb();

    await applyUsers(db, userRecords(450));

    await applyGroups(db, [
      {
        externalId: "group-1",
        name: "Everyone",
        members: userRecords(450).map((user) => ({ externalId: user.externalId })),
      },
    ]);

    expect(db.store.user_group).toHaveLength(1);
    expect(db.store.user_group_member).toHaveLength(450);
    expect(counts["insert:user_group_member"]).toBe(3);

    // A second identical page writes no memberships.
    counts["insert:user_group_member"] = 0;
    await applyGroups(db, [
      {
        externalId: "group-1",
        name: "Everyone",
        members: userRecords(450).map((user) => ({ externalId: user.externalId })),
      },
    ]);

    expect(counts["insert:user_group_member"]).toBe(0);
    expect(counts["delete:user_group_member"] ?? 0).toBe(0);
  });

  it("removes authoritative members in one delete per affected group", async () => {
    const { db, counts } = countingDb();

    await applyUsers(db, userRecords(300));
    const members = userRecords(300).map((user) => ({ externalId: user.externalId }));

    await applyGroups(db, [{ externalId: "group-1", name: "Everyone", members }]);

    const changed = new Set<string>();
    counts["delete:user_group_member"] = 0;

    await applyGroups(
      db,
      [
        {
          externalId: "group-1",
          name: "Everyone",
          members: members.slice(0, 50),
        },
      ],
      { authoritative: true, changedUserIds: changed },
    );

    expect(db.store.user_group_member).toHaveLength(50);
    expect(counts["delete:user_group_member"]).toBe(2);
    expect(changed.size).toBe(250);
  });
});
