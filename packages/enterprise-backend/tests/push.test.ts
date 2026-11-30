import { HttpClientTest } from "./httpClient.js";

const runTest = <A, E, R>(effect: Effect.Effect<A, E, R>) =>
  Effect.runPromise(effect.pipe(Effect.provide(HttpClientTest)) as Effect.Effect<A, E, never>);
import { beforeAll, describe, expect, it } from "vitest";
import type { Schema } from "effect";
import { Deferred, Effect, Fiber } from "effect";
import { TestClock } from "effect/testing";
import { exportPrivateKeyJwk, generateCaKeyPair, sealSecret } from "@mattrax/crypto";
import { schema } from "@mattrax/enterprise-core";
import { makeApplePush } from "../src/Device/push.ts";
import {
  classifyApplePushFailure,
  describeApplePushFailure,
  summarizeApplePushHealth,
} from "../src/Device/push.ts";

describe("classifyApplePushFailure", () => {
  it("treats Apple's invalid-token reasons as invalid_token", () => {
    for (const message of [
      'APNs rejected push (HTTP 400): {"reason":"BadDeviceToken"}',
      'APNs rejected push (HTTP 410): {"reason":"Unregistered"}',
      'APNs rejected push (HTTP 400): {"reason":"DeviceTokenNotForTopic"}',
      'APNs rejected push (HTTP 400): {"reason":"MissingDeviceToken"}',
    ])
      expect(classifyApplePushFailure(new Error(message))).toBe("invalid_token");
  });

  it("treats HTTP 410 as an invalid token even without a reason body", () => {
    expect(classifyApplePushFailure({ message: "APNs rejected push (HTTP 410)" })).toBe(
      "invalid_token",
    );
  });

  it("classifies transport and certificate failures as delivery_failed", () => {
    expect(classifyApplePushFailure({ message: "APNs request failed", cause: "ECONNRESET" })).toBe(
      "delivery_failed",
    );
    expect(
      classifyApplePushFailure({
        message: "APNs push requires a certificate and private key for this transport",
      }),
    ).toBe("delivery_failed");
  });
});

describe("describeApplePushFailure", () => {
  it("collapses whitespace and bounds the stored message", () => {
    const message = describeApplePushFailure(new Error(`bad\n\n${"x".repeat(400)}`));
    expect(message).not.toContain("\n");
    expect(message.length).toBe(255);
  });

  it("falls back to a stable message", () => {
    expect(describeApplePushFailure(null)).toBe("APNs push failed");
  });

  it("redacts upstream credentials before the message can be stored", () => {
    const message = describeApplePushFailure(
      new Error(
        'APNs rejected push (HTTP 400): user@corp.test {"reason":"BadDeviceToken","token":"SECRET"} -----BEGIN PRIVATE KEY----- abc',
      ),
    );

    expect(message).not.toContain("user@corp.test");
    expect(message).not.toContain("SECRET");
    expect(message).toContain("[email]");
    expect(message).toContain("[redacted]");
    expect(message).toContain("[pem]");
  });
});

describe("summarizeApplePushHealth", () => {
  it("counts configured, attempted, succeeded, failing and invalid devices", () => {
    const counts = summarizeApplePushHealth([
      {
        token: "t",
        pushMagic: "m",
        lastPushAt: new Date(),
        lastPushOkAt: new Date(),
        lastPushErrorCode: null,
        consecutivePushFailures: 0,
      },
      {
        token: "t",
        pushMagic: "m",
        lastPushAt: new Date(),
        lastPushOkAt: null,
        lastPushErrorCode: "delivery_failed",
        consecutivePushFailures: 2,
      },
      {
        token: "t",
        pushMagic: "m",
        lastPushAt: new Date(),
        lastPushOkAt: new Date("2026-01-01"),
        lastPushErrorCode: "invalid_token",
        consecutivePushFailures: 1,
      },
      // No credentials: not configured and never attempted.
      { token: null, pushMagic: null, consecutivePushFailures: 0 },
    ]);

    expect(counts).toEqual({
      configured: 3,
      attempted: 3,
      succeeded: 1,
      failing: 2,
      invalidToken: 1,
    });
  });

  it("does not count a failed device as succeeded", () => {
    const counts = summarizeApplePushHealth([
      { token: "t", pushMagic: "m", lastPushOkAt: new Date(), consecutivePushFailures: 1 },
    ]);

    expect(counts.succeeded).toBe(0);
    expect(counts.failing).toBe(1);
  });
});

describe("makeApplePush outbound backstop", () => {
  const authSecret = "push-test-secret";

  // The key and its sealed envelope are read-only here: every test builds its
  // own fake DB and captures its own effects. Generate once per file.
  let sealedKey: string;

  beforeAll(async () => {
    const keyPair = await generateCaKeyPair();
    const jwk = await exportPrivateKeyJwk(keyPair.privateKey);

    sealedKey = await sealSecret(authSecret, JSON.stringify(jwk));
  });

  /** Columns `pushAppleDevice` writes back to the device row. */
  type PushPatch = Partial<{
    lastPushAt: Date;
    lastPushOkAt: Date | null;
    lastPushError: string | null;
    lastPushErrorCode: string | null;
    consecutivePushFailures: number;
  }>;

  /** The audit row `pushAppleDevice` inserts when the failure state changes. */
  type PushAuditRow = Partial<{
    organizationId: string;
    actorEmail: string;
    action: string;
    targetType: string;
    targetId: string;
    metadata: Schema.Json;
  }>;

  /** Writes and audit rows the fake captured for assertions. */
  type PushCapture = { patch?: PushPatch; audit?: PushAuditRow[] };

  /** Minimal read/write surface used by `pushAppleDevice`. */
  const makeFakeDb = (
    sealedKey: string,
    captured: PushCapture,
    previousCode: string | null = null,
  ) => ({
    query: {
      device: {
        findFirst: () =>
          Effect.succeed({
            id: "device-1",
            proto: "apple",
            status: "enrolled",
            organizationId: "org-1",
          }),
      },
      deviceApple: {
        findFirst: () =>
          Effect.succeed({
            token: "token-1",
            pushMagic: "magic-1",
            topic: "com.apple.mgmt.External.acme",
            consecutivePushFailures: 0,
            lastPushErrorCode: previousCode,
          }),
      },
      applePushCertificate: {
        findFirst: () =>
          Effect.succeed({
            certPem: "CERT",
            encryptedKey: sealedKey,
            topic: "com.apple.mgmt.External.acme",
          }),
      },
    },
    insert: (table: typeof schema.auditLog | typeof schema.realtimeEvent) => ({
      values: (row: PushAuditRow) => {
        // The push path also appends a realtime notification; only the audit
        // row is what this assertion is about.
        if (table === schema.auditLog) captured.audit?.push(row);

        return Effect.void;
      },
    }),
    update: () => ({
      set: (patch: PushPatch) => ({
        where: () => {
          captured.patch = patch;

          return Effect.void;
        },
      }),
    }),
  });

  const makeApns = (push: () => Effect.Effect<void, Error>) =>
    // SAFETY: the push path only calls `name`, `available` and `push`; the rest of
    // the APNs service is credential/registration management.
    ({ name: "fake", available: true, push }) as never;

  /** Build the push service over the fake db with the given transport. */
  const makePush = (
    db: ReturnType<typeof makeFakeDb>,
    push: () => Effect.Effect<void, Error>,
    pushTimeoutMs: number,
  ) =>
    makeApplePush({
      // SAFETY: the fake implements the device/certificate reads and the update
      // the push path performs, but not the full Drizzle `EnterpriseDb`.
      db: db as never,
      // SAFETY: the core schema and the backend's generated schema are distinct
      // nominal objects over the same tables.
      schema,
      apns: makeApns(push),
      authSecret,
      pushTimeoutMs,
    });

  it("gives up on a transport that never settles and records delivery_failed", async () => {
    const captured: PushCapture = {};
    const started = Deferred.makeUnsafe<void>();

    const apple = makePush(
      makeFakeDb(sealedKey, captured),
      () => Deferred.succeed(started, undefined).pipe(Effect.andThen(Effect.never)),
      5,
    );

    await runTest(
      Effect.gen(function* () {
        const fiber = yield* Effect.forkChild(apple.pushAppleDevice("device-1"), {
          startImmediately: true,
        });
        // Gate virtual time on the transport starting so the 5ms backstop is
        // installed before the clock is advanced.
        yield* Deferred.await(started);
        yield* TestClock.adjust("5 millis");
        yield* Fiber.join(fiber);
      }).pipe(Effect.provide(TestClock.layer())),
    );

    expect(captured.patch).toMatchObject({ lastPushErrorCode: "delivery_failed" });
    expect(String(captured.patch?.lastPushError)).toContain("timed out");
  });

  it("stores a redacted failure message on the device", async () => {
    const captured: PushCapture = {};

    const apple = makePush(
      makeFakeDb(sealedKey, captured),
      () => Effect.fail(new Error("APNs rejected push (HTTP 400): user@corp.test token=SECRET")),
      5_000,
    );

    await runTest(
      apple.pushAppleDevice("device-1").pipe(Effect.provide(TestClock.layer())),
    );

    expect(captured.patch).toMatchObject({
      lastPushError: "APNs rejected push (HTTP 400): [email] token=[redacted]",
      lastPushErrorCode: "delivery_failed",
    });
  });

  it("rejects a stored key that is not an RSA private JWK", async () => {
    const captured: PushCapture = {};
    const malformed = await sealSecret(
      authSecret,
      JSON.stringify({ kty: "oct", k: "c2VjcmV0", d: "not-a-private-key" }),
    );
    let transports = 0;

    const apple = makePush(
      makeFakeDb(malformed, captured),
      () => {
        transports += 1;

        return Effect.void;
      },
      5_000,
    );

    await runTest(
      apple.pushAppleDevice("device-1").pipe(Effect.provide(TestClock.layer())),
    );

    // The key never reaches WebCrypto or the transport, so no outcome is
    // recorded as a delivery attempt.
    expect(transports).toBe(0);
    expect(captured.patch).toBeUndefined();
  });

  it("records success without waiting for the backstop", async () => {
    const captured: PushCapture = {};

    const apple = makePush(makeFakeDb(sealedKey, captured), () => Effect.void, 5_000);

    // On virtual time, completion itself proves the 5s backstop never had to
    // fire, so no wall-clock budget is asserted.
    await runTest(
      apple.pushAppleDevice("device-1").pipe(Effect.provide(TestClock.layer())),
    );

    expect(captured.patch).toMatchObject({ consecutivePushFailures: 0 });
  });

  it("writes a system audit event on the first invalid-token failure", async () => {
    const captured: PushCapture = { audit: [] };

    const apple = makePush(
      makeFakeDb(sealedKey, captured),
      () => Effect.fail(new Error('APNs rejected push (HTTP 410): {"reason":"Unregistered"}')),
      5_000,
    );

    await runTest(apple.pushAppleDevice("device-1"));
    expect(captured.patch).toMatchObject({ lastPushErrorCode: "invalid_token" });
    expect(captured.audit).toHaveLength(1);
    expect(captured.audit?.[0]).toMatchObject({
      organizationId: "org-1",
      actorEmail: "system",
      action: "device.push_invalid_token",
      targetType: "device",
      targetId: "device-1",
    });
  });

  it("does not audit a repeated invalid-token state or ordinary delivery failures", async () => {
    const repeated: PushCapture = { audit: [] };

    const repeatedApple = makePush(
      makeFakeDb(sealedKey, repeated, "invalid_token"),
      () => Effect.fail(new Error('APNs rejected push (HTTP 410): {"reason":"Unregistered"}')),
      5_000,
    );

    await runTest(repeatedApple.pushAppleDevice("device-1"));
    expect(repeated.audit).toHaveLength(0);

    const delivery: PushCapture = { audit: [] };

    const deliveryApple = makePush(
      makeFakeDb(sealedKey, delivery),
      () => Effect.fail(new Error("APNs request failed: ECONNRESET")),
      5_000,
    );

    await runTest(deliveryApple.pushAppleDevice("device-1"));
    expect(delivery.audit).toHaveLength(0);
  });
});
