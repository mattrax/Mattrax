import { beforeAll, describe, expect, it } from "vitest";
import { Deferred, Effect } from "effect";
import { exportPrivateKeyJwk, generateCaKeyPair, sealSecret } from "@mattrax/crypto";
import { schema } from "@mattrax/enterprise-core";
import { BackgroundDelivery, BackgroundDeliveryLive } from "@mattrax/mdm-core";
import type { BackgroundDeliveryService } from "@mattrax/mdm-core";
import { ApnsError } from "@mattrax/apns";
import type { ApnsService } from "@mattrax/apns";
import { makeApplePush } from "../src/Device/push.ts";
import { makeDb } from "./helpers.ts";
import type { Row } from "./helpers.ts";
import { HttpClientTest } from "./httpClient.ts";

const authSecret = "push-queue-test-secret";
const topic = "com.apple.mgmt.External.acme";

let sealedKey: string;

beforeAll(async () => {
  const keyPair = await generateCaKeyPair();
  const jwk = await exportPrivateKeyJwk(keyPair.privateKey);

  sealedKey = await sealSecret(authSecret, JSON.stringify(jwk));
});

const device = (id: string, organizationId = "org-1") => ({
  id,
  organizationId,
  proto: "apple",
  status: "enrolled",
});

const appleDevice = (deviceId: string, token = `token-${deviceId}`) => ({
  deviceId,
  token,
  pushMagic: `magic-${deviceId}`,
  topic,
  consecutivePushFailures: 0,
  lastPushErrorCode: null,
  lastPushAt: null,
  lastPushOkAt: null,
  lastPushError: null,
});

const certificate = (organizationId = "org-1") => ({
  organizationId,
  certPem: "CERT",
  encryptedKey: sealedKey,
  topic,
});

const makeApns = (
  push: (request: {
    readonly pushToken: string;
    readonly certPem?: string;
    readonly privateKeyPem?: string;
  }) => Effect.Effect<void, ApnsError>,
): ApnsService.Service => {
  // SAFETY: the push path only reads `available`, `transport` and `push`; the
  // rest of the service is certificate/registration management.
  return { available: true, transport: "test", push } as ApnsService.Service;
};

const run = <A, E>(effect: Effect.Effect<A, E, never>) => Effect.runPromise(effect);

describe("APNs background fan-out", () => {
  it("returns after the queue accepts the batch, then records each outcome in the job", async () => {
    const db = makeDb({
      device: [device("device-1"), device("device-2"), device("device-3")],
      device_apple: [appleDevice("device-1"), appleDevice("device-2"), appleDevice("device-3")],
      apple_push_certificate: [certificate()],
    });

    const started = Deferred.makeUnsafe<void>();
    const release = Deferred.makeUnsafe<void>();
    const completed = Deferred.makeUnsafe<{
      readonly requested: number;
      readonly succeeded: ReadonlyArray<string>;
      readonly failed: ReadonlyArray<{ readonly deviceId: string }>;
      readonly skipped: ReadonlyArray<string>;
      readonly queued: number;
      readonly dropped: number;
    }>();
    let inFlight = 0;

    const apns = makeApns(() =>
      Effect.gen(function* () {
        inFlight++;
        if (inFlight === 3) yield* Deferred.succeed(started, undefined);
        yield* Deferred.await(release);
        inFlight--;
      }),
    );

    const result = await run(
      Effect.gen(function* () {
        const delivery = yield* BackgroundDelivery;
        const apple = makeApplePush({
          db,
          schema,
          apns,
          authSecret,
          backgroundDelivery: delivery,
        });

        const batch = yield* apple.pushAppleDevices(["device-1", "device-2", "device-3"], {
          onComplete: (settled) => Deferred.succeed(completed, settled).pipe(Effect.asVoid),
        });

        // The request has returned with the devices accepted. No transport
        // has completed and no outcome has been written yet.
        expect(batch).toMatchObject({
          requested: 3,
          queued: 3,
          dropped: 0,
          succeeded: [],
          failed: [],
          skipped: [],
        });
        expect(db.store.device_apple?.every((row) => row.lastPushAt == null)).toBe(true);

        yield* Deferred.await(started);
        expect(inFlight).toBe(3);
        expect(db.store.device_apple?.every((row) => row.lastPushAt == null)).toBe(true);

        yield* Deferred.succeed(release, undefined);
        const settled = yield* Deferred.await(completed);

        expect(settled.succeeded).toEqual(["device-1", "device-2", "device-3"]);
        expect(settled.failed).toEqual([]);
        expect(settled.skipped).toEqual([]);
        expect(settled.queued).toBe(0);
        expect(settled.dropped).toBe(0);
        expect(
          settled.queued +
            settled.succeeded.length +
            settled.failed.length +
            settled.skipped.length +
            settled.dropped,
        ).toBe(settled.requested);
        expect(db.store.device_apple?.every((row) => row.lastPushAt instanceof Date)).toBe(true);
        expect(db.store.device_apple?.every((row) => row.consecutivePushFailures === 0)).toBe(true);
      }).pipe(
        Effect.provide(BackgroundDeliveryLive({ concurrency: 1 })),
        Effect.provide(HttpClientTest),
      ),
    );

    expect(result).toBeUndefined();
  });

  it("drops a batch when the bounded queue is full and reports queued: 0", async () => {
    const db = makeDb({
      device: [device("device-1"), device("device-2"), device("device-3")],
      device_apple: [appleDevice("device-1"), appleDevice("device-2"), appleDevice("device-3")],
      apple_push_certificate: [certificate()],
    });

    const started = Deferred.makeUnsafe<void>();
    const release = Deferred.makeUnsafe<void>();
    const second = Deferred.makeUnsafe<void>();
    const thirdDropped = Deferred.makeUnsafe<{
      readonly dropped: number;
      readonly queued: number;
    }>();
    let inFlight = 0;

    const apns = makeApns(() =>
      Effect.gen(function* () {
        inFlight++;
        if (inFlight === 1) yield* Deferred.succeed(started, undefined);
        yield* Deferred.await(release);
        inFlight--;
      }),
    );

    await run(
      Effect.gen(function* () {
        const delivery = yield* BackgroundDelivery;
        const apple = makeApplePush({
          db,
          schema,
          apns,
          authSecret,
          backgroundDelivery: delivery,
        });

        const first = yield* apple.pushAppleDevices(["device-1"]);
        yield* Deferred.await(started);

        // The worker is busy with the first job, so capacity 1 holds exactly
        // one more batch. The third batch is dropped rather than queued.
        const secondBatch = yield* apple.pushAppleDevices(["device-2"], {
          onComplete: () => Deferred.succeed(second, undefined).pipe(Effect.asVoid),
        });
        const third = yield* apple.pushAppleDevices(["device-3"], {
          onComplete: (settled) =>
            Deferred.succeed(thirdDropped, {
              queued: settled.queued,
              dropped: settled.dropped,
            }).pipe(Effect.asVoid),
        });

        expect(first.queued).toBe(1);
        expect(secondBatch.queued).toBe(1);
        expect(third.queued).toBe(0);
        expect(third.dropped).toBe(1);
        expect(yield* Deferred.await(thirdDropped)).toEqual({ queued: 0, dropped: 1 });

        yield* Deferred.succeed(release, undefined);
        yield* Deferred.await(second);
      }).pipe(
        Effect.provide(BackgroundDeliveryLive({ capacity: 1, concurrency: 1 })),
        Effect.provide(HttpClientTest),
      ),
    );

    // Dropping is best-effort, not a silent cross-tenant failure: devices that
    // were not queued keep their previous (never-attempted) state.
    const thirdRow = db.store.device_apple?.find((row) => row.deviceId === "device-3");
    expect(thirdRow?.lastPushAt).toBeNull();
  });

  it("completes an explicit inline batch without touching the queue", async () => {
    const db = makeDb({
      device: [device("device-1")],
      device_apple: [appleDevice("device-1")],
      apple_push_certificate: [certificate()],
    });
    let enqueued = 0;

    const delivery = {
      enqueue: () => {
        enqueued++;

        return Effect.succeed(true);
      },
      workerCount: Effect.succeed(0),
    } satisfies BackgroundDeliveryService;

    const completed = Deferred.makeUnsafe<{ readonly queued: number; readonly dropped: number }>();

    await run(
      Effect.gen(function* () {
        const apple = makeApplePush({
          db,
          schema,
          apns: makeApns(() => Effect.void),
          authSecret,
          backgroundDelivery: delivery,
        });

        const result = yield* apple.pushAppleDevices(["device-1"], {
          inline: true,
          onComplete: (settled) =>
            Deferred.succeed(completed, {
              queued: settled.queued,
              dropped: settled.dropped,
            }).pipe(Effect.asVoid),
        });

        // This mirrors a cron tick: the per-device outcome and its DB write are
        // finished before the caller's scoped database layer would close.
        expect(result).toMatchObject({
          requested: 1,
          succeeded: ["device-1"],
          queued: 0,
          dropped: 0,
        });
        expect(enqueued).toBe(0);
        expect(db.store.device_apple?.[0]?.lastPushAt).toBeInstanceOf(Date);
        expect(yield* Deferred.await(completed)).toEqual({ queued: 0, dropped: 0 });
      }).pipe(Effect.provide(HttpClientTest)),
    );
  });

  it("returns an empty batch without enqueuing or reading devices", async () => {
    const db = makeDb();
    const apple = makeApplePush({
      db,
      schema,
      apns: makeApns(() => Effect.void),
      authSecret,
    });

    const result = await Effect.runPromise(
      apple.pushAppleDevices([]).pipe(Effect.provide(HttpClientTest)),
    );

    expect(result).toEqual({
      requested: 0,
      succeeded: [],
      failed: [],
      skipped: [],
      queued: 0,
      dropped: 0,
    });
  });

  it("records invalid-token audits and redacted failures inside the job", async () => {
    const db = makeDb({
      device: [device("device-1", "org-1"), device("device-2", "org-2")],
      device_apple: [appleDevice("device-1"), appleDevice("device-2")],
      apple_push_certificate: [certificate("org-1"), certificate("org-2")],
    });

    // The in-memory db returns live row references; the snapshot a real MySQL
    // read would give makes the invalid-token transition observable.
    const findApple = db.query.deviceApple.findFirst;
    db.query.deviceApple.findFirst = (args: unknown) =>
      Effect.map(findApple(args), (row: Row | undefined) => (row ? { ...row } : undefined));

    const completed = Deferred.makeUnsafe<void>();
    const apns = makeApns(({ pushToken, privateKeyPem }) =>
      pushToken === "token-device-1"
        ? Effect.fail(
            new ApnsError({
              message: `APNs rejected push (HTTP 410): {"reason":"Unregistered"} key=${privateKeyPem ?? ""}`,
              reason: "rejected",
            }),
          )
        : Effect.void,
    );

    await run(
      Effect.gen(function* () {
        const delivery = yield* BackgroundDelivery;
        const apple = makeApplePush({
          db,
          schema,
          apns,
          authSecret,
          backgroundDelivery: delivery,
        });

        yield* apple.pushAppleDevices(["device-1", "device-2"], {
          onComplete: () => Deferred.succeed(completed, undefined).pipe(Effect.asVoid),
        });
        yield* Deferred.await(completed);
      }).pipe(
        Effect.provide(BackgroundDeliveryLive({ concurrency: 1 })),
        Effect.provide(HttpClientTest),
      ),
    );

    const failed = db.store.device_apple?.find((row) => row.deviceId === "device-1");
    const healthy = db.store.device_apple?.find((row) => row.deviceId === "device-2");

    expect(failed?.lastPushErrorCode).toBe("invalid_token");
    expect(failed?.consecutivePushFailures).toBe(1);
    expect(healthy?.lastPushErrorCode).toBeNull();
    expect(healthy?.consecutivePushFailures).toBe(0);

    // The transport receives the decrypted key, but the persisted diagnostic
    // must never retain it.
    expect(String(failed?.lastPushError)).not.toContain("PRIVATE KEY");
    expect(String(failed?.lastPushError)).not.toContain("BEGIN");

    const audits = db.store.audit_log ?? [];
    expect(audits).toHaveLength(1);
    expect(audits[0]).toMatchObject({
      organizationId: "org-1",
      action: "device.push_invalid_token",
      targetType: "device",
      targetId: "device-1",
    });
    expect(JSON.stringify(audits[0]?.metadata)).not.toContain("PRIVATE KEY");
  });
});
