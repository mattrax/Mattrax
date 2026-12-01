import { describe, expect, it } from "vitest";
import { Effect } from "effect";
import { HttpClient } from "effect/http";
import { sealSecret } from "@mattrax/crypto";
import { makeApnsService } from "@mattrax/apns";
import { createEnterpriseService } from "@mattrax/enterprise-api";
import type { BackgroundDeliveryService } from "@mattrax/mdm-core";
import { makeDb, makeTestEnterpriseConfig, makeTestR2, request, runEffect, schema } from "./helpers.js";

const now = new Date("2026-11-20T12:00:00.000Z");

/** A client that fails the test if a path unexpectedly performs HTTP. */
const httpClient = HttpClient.make(() => Effect.die(new Error("unexpected HTTP request in test")));

/** Run a request with the HTTP client the handler captures for a queued job. */
const runRequest = <A, E>(effect: Effect.Effect<A, E, any>) =>
  Effect.runPromise(
    effect.pipe(
      Effect.provideService(HttpClient.HttpClient, httpClient),
    ) as Effect.Effect<A, E, never>,
  );
const orgId = "org-1";
const authSecret = "restricted-software-handler-secret";

const user = {
  id: "user-1",
  name: "Owner",
  email: "owner@example.com",
  emailVerified: true,
  image: null,
  createdAt: now,
  updatedAt: now,
};

const rule = {
  id: "rule-1",
  organizationId: orgId,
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
  createdAt: now,
  updatedAt: now,
};

const assignment = {
  restrictedSoftwareId: "rule-1",
  organizationId: orgId,
  targetType: "device",
  targetId: "device-1",
  mode: "include",
  createdAt: now,
};

const application = {
  deviceId: "device-1",
  organizationId: orgId,
  bundleId: "com.example.Banned",
  name: "Banned App",
  version: "1.0",
  shortVersion: null,
  publisher: null,
  bundleSize: null,
  dynamicSize: null,
  hasUpdateAvailable: false,
  isManaged: false,
  lastReportedAt: now,
};

const violation = {
  id: "violation-1",
  organizationId: orgId,
  restrictedSoftwareId: "rule-1",
  deviceId: "device-1",
  platform: "apple",
  action: "kill-process",
  matchType: "bundle-id",
  matchKey: "com.example.banned",
  matchedBundleId: "com.example.Banned",
  applicationName: "Banned App",
  applicationVersion: "1.0",
  status: "open",
  enforcementState: "pending",
  enforcementDetail: null,
  occurrenceCount: 1,
  firstDetectedAt: now,
  lastEnforcedAt: null,
  lastDetectedAt: now,
  resolvedAt: null,
  notifiedAt: null,
  createdAt: now,
  updatedAt: now,
};

/** An RSA key the APNs push path can decrypt and import. */
const apnsPrivateKeyJwk = async () => {
  const pair = await crypto.subtle.generateKey(
    {
      name: "RSASSA-PKCS1-v1_5",
      hash: "SHA-256",
      modulusLength: 2048,
      publicExponent: new Uint8Array([1, 0, 1]),
    },
    true,
    ["sign", "verify"],
  );

  return crypto.subtle.exportKey("jwk", pair.privateKey);
};

/** A delivery queue that records jobs without running them, like the host. */
const makeQueue = (accepted: boolean) => {
  const jobs: Array<{
    readonly name: string;
    readonly effect: Effect.Effect<void, unknown>;
    readonly organizationId?: string;
  }> = [];
  let calls = 0;
  const service: BackgroundDeliveryService = {
    enqueue: (name, effect, context) =>
      Effect.sync(() => {
        calls += 1;

        if (accepted) jobs.push({ name, effect, organizationId: context?.organizationId });
        return accepted;
      }),
    workerCount: Effect.succeed(0),
  };

  return { service, jobs, calls: () => calls };
};

const setup = async (options: { readonly queue?: ReturnType<typeof makeQueue> } = {}) => {
  const pushes: unknown[] = [];
  const apns = makeApnsService({
    name: "fake",
    available: true,
    push: (input) =>
      Effect.sync(() => {
        pushes.push(input);
      }),
  });

  const encryptedKey = await sealSecret(
    authSecret,
    JSON.stringify(await apnsPrivateKeyJwk()),
  );

  const db = makeDb({
    account: [user],
    organization: [
      {
        id: orgId,
        name: "Acme",
        slug: "acme",
        requireMfa: false,
        scriptsEnabled: true,
        createdAt: now,
        updatedAt: now,
      },
    ],
    member: [
      {
        id: "member-1",
        organizationId: orgId,
        accountId: user.id,
        role: "owner",
        customRoleId: null,
        createdAt: now,
        updatedAt: now,
      },
    ],
    device: [
      {
        id: "device-1",
        organizationId: orgId,
        proto: "apple",
        status: "enrolled",
        name: "Mac",
        osEdition: "macOS",
        enrolledAt: now,
        lastSeenAt: now,
      },
    ],
    device_apple: [
      {
        deviceId: "device-1",
        token: "device-token",
        pushMagic: "push-magic",
        topic: "com.apple.mgmt.External.acme",
      },
    ],
    apple_push_certificate: [
      {
        organizationId: orgId,
        email: "admin@example.com",
        topic: "com.apple.mgmt.External.acme",
        certPem: "cert",
        encryptedKey,
        updatedAt: now,
      },
    ],
    restricted_software: [rule],
    restricted_software_assignment: [assignment],
    device_application: [application],
    restricted_software_violation: [violation],
  });

  const auth = {
    requireUser: () => Effect.succeed({ user, apiToken: undefined }),
    requireStepUp: () => Effect.void,
    listApiTokens: () => Effect.succeed({ tokens: [] }),
    createApiToken: () => Effect.die("not used"),
    revokeApiToken: () => Effect.succeed({ status: "ok" }),
    requestEmailChange: () => Effect.succeed({ status: "ok" }),
    verifyEmailChange: () => Effect.succeed({ status: "ok" }),
  };

  const service = createEnterpriseService(
    makeTestEnterpriseConfig({
      db,
      schema,
      origin: "https://enterprise.test",
      // SAFETY: no restricted-software path reads object storage.
      r2: makeTestR2(),
      // SAFETY: the fake implements only the auth methods these handlers use.
      auth: auth as never,
      authSecret,
      apns,
      backgroundDelivery: options.queue?.service,
    }),
  );

  return { db, service, pushes, headers: { cookie: "mattrax_session=test" } };
};

describe("restricted software rule edits", () => {
  it("does not reconcile the fleet or push devices for a notification-email edit", async () => {
    const { db, service, pushes, headers } = await setup();

    const result = await runEffect(
      service.patchRestrictedSoftware(request(headers), orgId, "rule-1", {
        notificationEmails: ["security@example.com"],
      }),
    );

    expect(result).toEqual({ status: "ok" });
    expect(db.store.restricted_software[0]).toMatchObject({
      notificationEmails: ["security@example.com"],
    });
    expect(pushes).toHaveLength(0);
    expect(db.store.restricted_software_violation![0]).toMatchObject({ status: "open" });
  });

  it("re-delivers when the name changes because it is embedded in the profile", async () => {
    const { db, service, pushes, headers } = await setup();

    await runEffect(
      service.patchRestrictedSoftware(request(headers), orgId, "rule-1", {
        name: "Renamed rule",
      }),
    );

    expect(pushes).toHaveLength(1);
    expect(db.store.restricted_software[0]).toMatchObject({ name: "Renamed rule" });
  });

  it("reconciles and wakes devices when another executable field changes", async () => {
    const { db, service, pushes, headers } = await setup();

    await runEffect(
      service.patchRestrictedSoftware(request(headers), orgId, "rule-1", { enabled: false }),
    );

    expect(pushes).toHaveLength(1);
    expect(db.store.restricted_software_violation![0]).toMatchObject({ status: "resolved" });
  });

  it("reconciles and wakes the affected devices after an assignment change", async () => {
    const { db, service, pushes, headers } = await setup();

    await runEffect(
      service.patchRestrictedSoftwareAssignments(request(headers), orgId, "rule-1", {
        unassign: [{ targetType: "device", targetId: "device-1" }],
      }),
    );

    expect(pushes).toHaveLength(1);
    expect(db.store.restricted_software_assignment).toHaveLength(0);
    // The device no longer has an applicable rule, so its violation resolves.
    expect(db.store.restricted_software_violation![0]).toMatchObject({ status: "resolved" });
  });

  it("queues executable work and returns before the fleet is contacted", async () => {
    const queue = makeQueue(true);
    const { db, service, pushes, headers } = await setup({ queue });

    const result = await runRequest(
      service.patchRestrictedSoftware(request(headers), orgId, "rule-1", { enabled: false }),
    );

    expect(result).toEqual({ status: "ok" });
    expect(queue.calls()).toBe(1);
    expect(queue.jobs).toHaveLength(1);
    expect(queue.jobs[0]).toMatchObject({
      name: "restricted-software.reconcile",
      organizationId: orgId,
    });
    expect(pushes).toHaveLength(0);
    expect(db.store.restricted_software_violation![0]).toMatchObject({ status: "open" });

    // Running the accepted job performs the same pipeline the inline path does.
    // The APNs fan-out is itself queued, so it becomes a second job.
    await runEffect(queue.jobs[0]!.effect);

    expect(queue.jobs.map((job) => job.name)).toEqual([
      "restricted-software.reconcile",
      "apns.push.batch",
    ]);
    expect(db.store.restricted_software_violation![0]).toMatchObject({ status: "resolved" });
  });

  it("queues assignment work and keeps the edit when the queue drops it", async () => {
    const accepted = makeQueue(true);
    const acceptedSetup = await setup({ queue: accepted });

    await runRequest(
      acceptedSetup.service.patchRestrictedSoftwareAssignments(
        request(acceptedSetup.headers),
        orgId,
        "rule-1",
        { unassign: [{ targetType: "device", targetId: "device-1" }] },
      ),
    );

    expect(accepted.calls()).toBe(1);
    expect(accepted.jobs).toHaveLength(1);

    const dropped = makeQueue(false);
    const droppedSetup = await setup({ queue: dropped });

    const result = await runRequest(
      droppedSetup.service.patchRestrictedSoftware(request(droppedSetup.headers), orgId, "rule-1", {
        name: "Renamed rule",
      }),
    );

    expect(result).toEqual({ status: "ok" });
    expect(dropped.calls()).toBe(1);
    expect(dropped.jobs).toHaveLength(0);
    expect(droppedSetup.pushes).toHaveLength(0);
    // The edit is committed even though delivery was dropped; devices poll.
    expect(droppedSetup.db.store.restricted_software[0]).toMatchObject({ name: "Renamed rule" });
  });
});
