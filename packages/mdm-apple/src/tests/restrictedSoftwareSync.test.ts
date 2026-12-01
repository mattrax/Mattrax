import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import { Db, schema } from "@mattrax/enterprise-core";
import { scriptAgentToken } from "@mattrax/enterprise-domain";
import {
  RESTRICTED_SOFTWARE_PROFILE_IDENTIFIER_PREFIX,
  restrictedSoftwareProfileDocumentIdentifier,
} from "@mattrax/dm-apple";
import { profileDigest, syncRestrictedSoftwareProfiles } from "@mattrax/mdm-apple";
import { makeDb, tableName } from "./fake-db.js";
import type { Row } from "./fake-db.js";
import { RESTRICTED_SOFTWARE_PROFILE_FORMAT_VERSION } from "../restrictedSoftwareDelivery.js";

const origin = "https://restricted.test";
const authSecret = "restricted-software-sync-secret";
const at = new Date("2026-11-20T12:00:00.000Z");

const ruleBase = {
  id: "rule-1",
  organizationId: "org-1",
  name: "Block banned",
  platform: "apple",
  matchType: "bundle-id",
  matchValue: "com.example.Banned",
  matchKey: "com.example.banned",
  action: "kill-process",
  message: null,
  notificationEmails: [],
  enabled: true,
  createdByAccountId: null,
  createdAt: at,
  updatedAt: at,
};

const rule = (overrides: Partial<typeof ruleBase> = {}) => ({ ...ruleBase, ...overrides });

const assignment = {
  restrictedSoftwareId: "rule-1",
  organizationId: "org-1",
  targetType: "device",
  targetId: "device-1",
  mode: "include",
  createdAt: at,
};

/** A long retained profile history, newest last. */
const history = (count = 200) =>
  Array.from({ length: count }, (_, index) => ({
    id: `command-${index}`,
    organizationId: "org-1",
    deviceId: "device-1",
    requestType: "InstallProfile",
    payload: { Identifier: `history-${index}` },
    userId: null,
    status: "succeeded",
    dedupeKey: null,
    expiresAt: null,
    resultStatus: "Acknowledged",
    resultDetail: null,
    createdAt: new Date(at.getTime() + index),
    updatedAt: new Date(at.getTime() + index),
  }));

const tokenDigestFor = async (secret = authSecret) =>
  profileDigest(new TextEncoder().encode(await scriptAgentToken("device-1", secret)));

type RecordedStateOverrides = Readonly<{
  formatVersion?: number;
  throughCommandId?: string | null;
  serverUrl?: string;
  tokenDigest?: string;
  profiles?: ReadonlyArray<Row>;
}>;

const state = (tokenDigest: string, overrides: RecordedStateOverrides = {}) => ({
  formatVersion: RESTRICTED_SOFTWARE_PROFILE_FORMAT_VERSION,
  throughCommandId: "command-199",
  serverUrl: `${origin}/api`,
  tokenDigest,
  profiles: [],
  ...overrides,
});

const recordedProfile = () => ({
  ruleId: "rule-1",
  identifier: restrictedSoftwareProfileDocumentIdentifier("rule-1"),
  digest: "recorded-digest",
  updatedAt: at.toISOString(),
});

const setup = (options: {
  readonly rules?: ReadonlyArray<Row>;
  readonly assignments?: ReadonlyArray<Row>;
  readonly commands?: ReadonlyArray<Row>;
  readonly state?: unknown;
}) =>
  makeDb({
    [tableName(schema.device)]: [
      {
        id: "device-1",
        organizationId: "org-1",
        proto: "apple",
        osEdition: "macOS",
        status: "enrolled",
        name: "Device",
        enrolledAt: at,
        lastSeenAt: at,
      },
    ],
    [tableName(schema.deviceApple)]: [
      { deviceId: "device-1", restrictedSoftwareProfiles: options.state ?? null },
    ],
    [tableName(schema.restrictedSoftware)]: [...(options.rules ?? [])],
    [tableName(schema.restrictedSoftwareAssignment)]: [...(options.assignments ?? [])],
    [tableName(schema.deviceCommand)]: [...(options.commands ?? [])],
  });

const runSync = (
  db: ReturnType<typeof setup>,
  options: {
    readonly osEdition?: string;
    readonly authSecret?: string | null;
    readonly origin?: string;
  } = {},
) =>
  Effect.runPromise(
    syncRestrictedSoftwareProfiles({
      device: {
        id: "device-1",
        organizationId: "org-1",
        proto: "apple",
        osEdition: options.osEdition ?? "macOS",
      },
      at,
      authSecret:
        options.authSecret === null ? undefined : (options.authSecret ?? authSecret),
      origin: options.origin ?? origin,
    }).pipe(Effect.provideService(Db, db as never)) as Effect.Effect<void, never, never>,
  );

/** Selects that returned more than a handful of rows read the retained history. */
const fullHistoryReads = (selections: ReadonlyArray<{ table: string; rows: number }>) =>
  selections.filter((selection) => selection.table === "device_command" && selection.rows > 10)
    .length;

/** The command payloads this test seeds and inspects. */
type CommandPayload = {
  readonly Identifier?: string;
  readonly Payload?: string;
};

/** Restricted-software profile commands this sync queued. */
const restrictedCommands = (db: ReturnType<typeof setup>) =>
  (db.store.device_command ?? []).filter((row) => {
    const payload = row.payload as CommandPayload | null;

    if (row.requestType === "RemoveProfile") {
      const identifier = payload?.Identifier;

      return (
        typeof identifier === "string" &&
        identifier.startsWith(RESTRICTED_SOFTWARE_PROFILE_IDENTIFIER_PREFIX)
      );
    }

    if (row.requestType !== "InstallProfile") return false;

    const encoded = payload?.Payload;

    if (typeof encoded !== "string") return false;

    try {
      return atob(encoded).includes(RESTRICTED_SOFTWARE_PROFILE_IDENTIFIER_PREFIX);
    } catch {
      return false;
    }
  });

describe("Apple restricted-software sync", () => {
  it("skips the retained history and profile serialisation when the recorded state is current", async () => {
    const db = setup({
      rules: [rule()],
      assignments: [assignment],
      commands: history(200),
      state: state(await tokenDigestFor(), { profiles: [recordedProfile()] }),
    });

    await runSync(db);

    expect(fullHistoryReads(db.selections)).toBe(0);
    expect(restrictedCommands(db)).toHaveLength(0);
  });

  it("replays once when a newer profile command makes the record unconfirmed", async () => {
    const db = setup({
      rules: [rule()],
      assignments: [assignment],
      commands: history(200),
      // The newest successful command is command-199, so the record is stale.
      state: state(await tokenDigestFor(), {
        throughCommandId: "command-198",
        profiles: [recordedProfile()],
      }),
    });

    await runSync(db);

    expect(fullHistoryReads(db.selections)).toBe(1);
    expect(restrictedCommands(db)).toHaveLength(1);
  });

  it("installs a changed rule from the recorded installed set without replaying history", async () => {
    const db = setup({
      rules: [rule({ updatedAt: new Date(at.getTime() + 60_000) })],
      assignments: [assignment],
      commands: history(200),
      state: state(await tokenDigestFor(), { profiles: [recordedProfile()] }),
    });

    await runSync(db);

    // The command history did not change, so the recorded installed set is
    // still accurate; only the desired profile has to be rebuilt.
    expect(fullHistoryReads(db.selections)).toBe(0);
    expect(restrictedCommands(db)).toHaveLength(1);
    // The queued command makes the real state unconfirmed, so the record must
    // not claim the profile is installed yet.
    expect(db.store.device_apple![0]!.restrictedSoftwareProfiles).toMatchObject({
      throughCommandId: null,
      profiles: [],
    });
  });

  it("reinstalls when the delivery origin changes", async () => {
    const db = setup({
      rules: [rule()],
      assignments: [assignment],
      commands: history(200),
      state: state(await tokenDigestFor(), {
        serverUrl: "https://old.test/api",
        profiles: [recordedProfile()],
      }),
    });

    await runSync(db);

    expect(fullHistoryReads(db.selections)).toBe(0);
    expect(restrictedCommands(db)).toHaveLength(1);
  });

  it("reinstalls when the agent token secret rotates", async () => {
    const db = setup({
      rules: [rule()],
      assignments: [assignment],
      commands: history(200),
      state: state(await tokenDigestFor("previous-secret"), { profiles: [recordedProfile()] }),
    });

    await runSync(db);

    expect(fullHistoryReads(db.selections)).toBe(0);
    expect(restrictedCommands(db)).toHaveLength(1);
  });

  it("reinstalls when the profile builder version changes", async () => {
    const db = setup({
      rules: [rule()],
      assignments: [assignment],
      commands: history(200),
      state: state(await tokenDigestFor(), {
        formatVersion: RESTRICTED_SOFTWARE_PROFILE_FORMAT_VERSION - 1,
        profiles: [recordedProfile()],
      }),
    });

    await runSync(db);

    expect(fullHistoryReads(db.selections)).toBe(0);
    expect(restrictedCommands(db)).toHaveLength(1);
  });

  it("leaves the record unconfirmed when AUTH_SECRET is missing", async () => {
    const db = setup({
      rules: [rule()],
      assignments: [assignment],
      commands: history(200),
      state: state(await tokenDigestFor(), { profiles: [recordedProfile()] }),
    });

    await runSync(db, { authSecret: null });

    expect(restrictedCommands(db)).toHaveLength(0);
    expect(db.store.device_apple![0]!.restrictedSoftwareProfiles).toMatchObject({
      formatVersion: RESTRICTED_SOFTWARE_PROFILE_FORMAT_VERSION,
      throughCommandId: null,
    });
  });

  it("checks the platform first and records an empty iOS state", async () => {
    const current = setup({
      commands: history(200),
      state: state(await tokenDigestFor()),
    });

    await runSync(current, { osEdition: "iOS" });

    expect(fullHistoryReads(current.selections)).toBe(0);
    expect(restrictedCommands(current)).toHaveLength(0);

    const first = setup({ commands: history(200) });

    await runSync(first, { osEdition: "iOS" });

    expect(fullHistoryReads(first.selections)).toBe(1);
    expect(restrictedCommands(first)).toHaveLength(0);
    expect(first.store.device_apple![0]!.restrictedSoftwareProfiles).toMatchObject({
      profiles: [],
    });
  });

  it("short-circuits a Mac with no applicable rules", async () => {
    const current = setup({ commands: history(200), state: state(await tokenDigestFor()) });

    await runSync(current);

    expect(fullHistoryReads(current.selections)).toBe(0);
    expect(restrictedCommands(current)).toHaveLength(0);

    const first = setup({ commands: history(200) });

    await runSync(first);

    expect(fullHistoryReads(first.selections)).toBe(1);
    expect(restrictedCommands(first)).toHaveLength(0);
  });
});
