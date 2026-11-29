import { Deferred, Effect, Fiber } from "effect";
import { TestClock } from "effect/testing";
import { describe, expect, it } from "vitest";
import { checkReadiness } from "./readiness.js";

const base = { version: "1.2.3", deploymentId: "deploy-1" };

const databaseOk = () => Effect.void;

describe("readiness probe", () => {
  it("returns 200 when the database check succeeds", async () => {
    const result = await Effect.runPromise(checkReadiness({ ...base, checkDatabase: databaseOk }));

    expect(result.httpStatus).toBe(200);
    expect(result.body).toMatchObject({
      status: "ok",
      version: "1.2.3",
      deploymentId: "deploy-1",
      checks: { database: "ok" },
    });
    expect(result.body.reason).toBeUndefined();
  });

  it("returns 503 with a generic reason when the check fails", async () => {
    const result = await Effect.runPromise(
      checkReadiness({
        ...base,
        checkDatabase: () =>
          Effect.fail(new Error("connection refused for user admin@example.com")),
      }),
    );

    expect(result.httpStatus).toBe(503);
    expect(result.body).toMatchObject({
      status: "unavailable",
      checks: { database: "error" },
      reason: "check_failed",
    });
    // Dependency error text is never echoed to the probe caller.
    expect(JSON.stringify(result.body)).not.toContain("admin@example.com");
  });

  it("returns 503 with a timeout reason instead of hanging when the check never settles", async () => {
    const result = await Effect.runPromise(
      Effect.gen(function* () {
        const started = yield* Deferred.make<void>();
        const fiber = yield* Effect.forkChild(
          checkReadiness({
            ...base,
            timeoutMs: 10,
            checkDatabase: () =>
              Deferred.succeed(started, undefined).pipe(Effect.andThen(Effect.never)),
          }),
          { startImmediately: true },
        );

        yield* Deferred.await(started);
        yield* TestClock.adjust(10);

        return yield* Fiber.join(fiber);
      }).pipe(Effect.provide(TestClock.layer())),
    );

    expect(result.httpStatus).toBe(503);
    expect(result.body.reason).toBe("timeout");
    expect(result.body.checks.database).toBe("error");
  });

  it("does not infer a timeout from the dependency's error text", async () => {
    const result = await Effect.runPromise(
      checkReadiness({
        ...base,
        checkDatabase: () => Effect.fail(new Error("readiness check timed out")),
      }),
    );

    expect(result.httpStatus).toBe(503);
    expect(result.body.reason).toBe("check_failed");
  });

  it("turns a synchronous probe failure into a stable 503", async () => {
    const result = await Effect.runPromise(
      checkReadiness({
        ...base,
        checkDatabase: () => {
          throw new Error("databaseLayer exploded");
        },
      }),
    );

    expect(result.httpStatus).toBe(503);
    expect(result.body).toMatchObject({
      status: "unavailable",
      checks: { database: "error" },
      reason: "check_failed",
    });
    expect(JSON.stringify(result.body)).not.toContain("databaseLayer exploded");
  });

  it("omits a missing deployment id", async () => {
    const result = await Effect.runPromise(
      checkReadiness({ version: "1.2.3", checkDatabase: databaseOk }),
    );

    expect(result.body.deploymentId).toBeNull();
  });

  it("reports storage and mailer as ok when both probes pass", async () => {
    const result = await Effect.runPromise(
      checkReadiness({
        ...base,
        checkDatabase: databaseOk,
        checkStorage: () => Effect.succeed("ok"),
        checkMailer: () => Effect.succeed("ok"),
      }),
    );

    expect(result.httpStatus).toBe(200);
    expect(result.body).toMatchObject({
      status: "ok",
      checks: { database: "ok", storage: "ok", mailer: "ok" },
    });
  });

  it("stays ready but degraded when email is intentionally disabled", async () => {
    const result = await Effect.runPromise(
      checkReadiness({
        ...base,
        checkDatabase: databaseOk,
        checkStorage: () => Effect.succeed("ok"),
        checkMailer: () => Effect.succeed("skipped"),
      }),
    );

    expect(result.httpStatus).toBe(200);
    expect(result.body).toMatchObject({
      status: "degraded",
      checks: { database: "ok", storage: "ok", mailer: "skipped" },
    });
    expect(result.body.reason).toBeUndefined();
  });

  it("returns 503 when object storage fails", async () => {
    const result = await Effect.runPromise(
      checkReadiness({
        ...base,
        checkDatabase: databaseOk,
        checkStorage: () => Effect.fail(new Error("R2 put failed for token secret")),
        checkMailer: () => Effect.succeed("ok"),
      }),
    );

    expect(result.httpStatus).toBe(503);
    expect(result.body).toMatchObject({
      status: "unavailable",
      checks: { database: "ok", storage: "error", mailer: "ok" },
      reason: "check_failed",
    });
    expect(JSON.stringify(result.body)).not.toContain("secret");
  });

  it("returns 503 when the mailer is missing rather than silently skipping", async () => {
    const result = await Effect.runPromise(
      checkReadiness({
        ...base,
        checkDatabase: databaseOk,
        checkStorage: () => Effect.succeed("ok"),
        checkMailer: () => Effect.fail(new Error("no outbound email binding is configured")),
      }),
    );

    expect(result.httpStatus).toBe(503);
    expect(result.body.checks.mailer).toBe("error");
  });

  it("bounds each check independently", async () => {
    const result = await Effect.runPromise(
      Effect.gen(function* () {
        const mailerStarted = yield* Deferred.make<void>();
        const fiber = yield* Effect.forkChild(
          checkReadiness({
            ...base,
            timeoutMs: 10,
            checkDatabase: databaseOk,
            checkStorage: () => Effect.succeed("ok"),
            checkMailer: () =>
              Deferred.succeed(mailerStarted, undefined).pipe(Effect.andThen(Effect.never)),
          }),
          { startImmediately: true },
        );

        yield* Deferred.await(mailerStarted);
        yield* TestClock.adjust(10);

        return yield* Fiber.join(fiber);
      }).pipe(Effect.provide(TestClock.layer())),
    );

    // Only the mailer's deadline expires; the other two checks still settle
    // normally, so they must not be reported as failures.
    expect(result.httpStatus).toBe(503);
    expect(result.body.reason).toBe("timeout");
    expect(result.body.checks).toMatchObject({ database: "ok", storage: "ok", mailer: "error" });
  });

  it("joins the checks instead of running them one after another", async () => {
    const result = await Effect.runPromise(
      Effect.gen(function* () {
        const storageStarted = yield* Deferred.make<void>();
        const mailerStarted = yield* Deferred.make<void>();
        const release = yield* Deferred.make<void>();

        const fiber = yield* Effect.forkChild(
          checkReadiness({
            ...base,
            checkDatabase: () => Effect.void,
            checkStorage: () =>
              Deferred.succeed(storageStarted, undefined).pipe(
                Effect.andThen(Deferred.await(release)),
                Effect.as("ok" as const),
              ),
            checkMailer: () =>
              Deferred.succeed(mailerStarted, undefined).pipe(
                Effect.andThen(Deferred.await(release)),
                Effect.as("ok" as const),
              ),
          }),
          { startImmediately: true },
        );

        // Both probes must be in flight at once; a sequential join would hang
        // on the second start signal.
        yield* Effect.all([Deferred.await(storageStarted), Deferred.await(mailerStarted)], {
          concurrency: 2,
        });
        yield* Deferred.succeed(release, undefined);

        return yield* Fiber.join(fiber);
      }),
    );

    expect(result.httpStatus).toBe(200);
  });
});
