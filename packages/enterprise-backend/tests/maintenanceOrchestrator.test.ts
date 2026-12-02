import { Effect, Layer } from "effect";
import { TestConsole } from "effect/testing";
import { describe, expect, it } from "vitest";
import { Db, R2 } from "@mattrax/enterprise-core";
import {
  ALL_MAINTENANCE_SWEEPS,
  runMaintenance,
  runMaintenanceSweeps,
} from "../src/Tenant/maintenance.ts";
import type { MaintenanceSweepDefinition } from "../src/Tenant/sweeps/types.ts";
import { makeDb, makeTestR2, runEffect } from "./helpers.js";
import { HttpClientTest } from "./httpClient.js";

const now = new Date("2026-11-10T12:00:00.000Z");

describe("maintenance orchestrator", () => {
  it("runs only the supplied sweeps, in order, with one shared clock", async () => {
    const db = makeDb();
    const calls: string[] = [];
    const sweeps: ReadonlyArray<MaintenanceSweepDefinition> = [
      {
        name: "first",
        run: (_options, context) =>
          Effect.sync(() => {
            calls.push(`first:${context.now.toISOString()}`);

            return { expiredInvitations: 2 };
          }),
      },
      {
        name: "second",
        run: (_options, context) =>
          Effect.sync(() => {
            calls.push(`second:${context.now.toISOString()}`);

            return { staleDevices: 3 };
          }),
      },
    ];

    const result = await runEffect(
      runMaintenanceSweeps(sweeps, { now }).pipe(Effect.provideService(Db, db)),
    );

    expect(calls).toEqual([`first:${now.toISOString()}`, `second:${now.toISOString()}`]);
    expect(result).toMatchObject({
      expiredInvitations: 2,
      staleDevices: 3,
      // Sweeps outside the supplied subset still report a zero counter.
      expiredAuthSessions: 0,
      billingUsageReported: 0,
    });
  });

  it("runMaintenance config.sweeps runs only the selected subset", async () => {
    const db = makeDb();
    db.store.invitation.push({
      id: "pending",
      organizationId: "org-1",
      email: "pending@example.com",
      role: "member",
      status: "pending",
      expiresAt: new Date(now.getTime() - 24 * 60 * 60 * 1000),
      createdAt: now,
      updatedAt: now,
    });
    const sweeps: ReadonlyArray<MaintenanceSweepDefinition> = [
      {
        name: "selected",
        run: () => Effect.sync(() => ({ staleDevices: 4 })),
      },
    ];

    const result = await runEffect(
      runMaintenance({ now }, { sweeps }).pipe(Effect.provideService(Db, db)),
    );

    expect(result.staleDevices).toBe(4);
    // The real invitation sweep was not selected, so the row is untouched.
    expect(result.expiredInvitations).toBe(0);
    expect(db.store.invitation[0]).toMatchObject({ status: "pending" });
  });

  it("isolates a sweep failure so every later sweep still runs", async () => {
    const db = makeDb();
    const calls: string[] = [];
    const sweeps: ReadonlyArray<MaintenanceSweepDefinition> = [
      {
        name: "before",
        run: () =>
          Effect.sync(() => {
            calls.push("before");

            return { expiredInvitations: 1 };
          }),
      },
      {
        name: "boom",
        run: () =>
          Effect.suspend(() => {
            calls.push("boom");

            return Effect.fail(new Error("sweep failed"));
          }),
      },
      {
        name: "after",
        run: () =>
          Effect.sync(() => {
            calls.push("after");

            return { expiredAuthSessions: 2 };
          }),
      },
    ];

    const outcome = await Effect.runPromise(
      Effect.gen(function* () {
        const result = yield* runMaintenanceSweeps(sweeps, { now }).pipe(
          Effect.provideService(Db, db),
        );

        const logs = yield* TestConsole.logLines;

        return {
          result,
          lines: logs.map((entry) => (typeof entry === "string" ? entry : JSON.stringify(entry))),
        };
      }).pipe(
        Effect.provide(
          Layer.mergeAll(TestConsole.layer, HttpClientTest, Layer.succeed(R2, makeTestR2())),
        ),
      ),
    );

    expect(calls).toEqual(["before", "boom", "after"]);
    // The failed sweep contributes no counters and does not erase earlier ones.
    expect(outcome.result).toMatchObject({
      expiredInvitations: 1,
      staleDevices: 0,
      expiredAuthSessions: 2,
    });
    expect(outcome.lines.some((line) => line.includes("Maintenance sweep boom failed"))).toBe(true);
  });

  it("passes a sweep's context to the next sweep", async () => {
    const db = makeDb();
    const sweeps: ReadonlyArray<MaintenanceSweepDefinition> = [
      {
        name: "certificate",
        run: (_options, context) =>
          Effect.sync(() => {
            context.serverCertificateState = {
              configured: true,
              expiresAt: null,
              daysLeft: null,
              level: "unknown",
              origin: "https://e.mattrax.app",
              hostname: "e.mattrax.app",
              checkedAt: now.toISOString(),
              subject: null,
              issuer: null,
              authorized: false,
              authorizationError: null,
              error: null,
            };

            return { serverCertificateChecked: 1 };
          }),
      },
      {
        name: "issuance",
        run: (_options, context) =>
          Effect.sync(() => ({
            missingDomainCertificates: context.serverCertificateState ? 1 : 0,
          })),
      },
    ];

    const result = await runEffect(
      runMaintenanceSweeps(sweeps, { now }).pipe(Effect.provideService(Db, db)),
    );

    expect(result.serverCertificateChecked).toBe(1);
    expect(result.missingDomainCertificates).toBe(1);
  });

  it("keeps the standard daily order stable", () => {
    expect(ALL_MAINTENANCE_SWEEPS.map((sweep) => sweep.name)).toEqual([
      "invitations",
      "stale-devices",
      "auth-sessions",
      "retention",
      "scep-lifecycle",
      "server-certificate",
      "credential-issuance",
      "credential-alerts",
      "dashboard-reports",
      "software-licence-alerts",
      "email-outbox",
      "webhooks",
      "group-membership",
      "apple-inventory",
      "vpp-sync",
      "commands",
      "fleet-migrations",
      "archive-retention",
      "security-retention",
      "billing-usage",
      "tenant-jobs",
    ]);
  });
});
