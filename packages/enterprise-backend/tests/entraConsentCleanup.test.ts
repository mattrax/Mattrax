import { Effect } from "effect";
import type { HttpClient } from "effect/http";
import { describe, expect, it } from "vitest";
import { Db, R2 } from "@mattrax/enterprise-core";
import { runEntraConsentCleanupSweep } from "../src/Tenant/sweeps/entraConsent.ts";
import { makeDb, makeTestR2, runEffect } from "./helpers.js";

const now = new Date("2026-11-10T12:00:00.000Z");
const DAY = 24 * 60 * 60 * 1_000;

const run = <A, E>(
  db: ReturnType<typeof makeDb>,
  effect: Effect.Effect<A, E, Db | R2 | HttpClient.HttpClient>,
) => runEffect(effect.pipe(Effect.provideService(Db, db), Effect.provideService(R2, makeTestR2())));

const audit = (
  id: string,
  organizationId: string,
  action: string,
  azureTenantId: string,
  createdAt = now,
) => ({
  id,
  organizationId,
  actorAccountId: null,
  actorEmail: null,
  actorType: "system",
  category: "system",
  action,
  targetType: "sso",
  targetId: organizationId,
  metadata: {
    azureTenantId,
    result: action === "sso.consent_revocation_queued" ? "pending" : "revoked",
  },
  ip: null,
  userAgent: null,
  deviceId: null,
  deviceCertificateFingerprint: null,
  deviceCertificateSerial: null,
  principalId: null,
  protocol: null,
  createdAt,
});

describe("runEntraConsentCleanupSweep", () => {
  it("retries only queued entries without a terminal audit row", async () => {
    const db = makeDb();
    const tenantA = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";
    const tenantB = "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb";

    db.store.audit_log.push(
      audit("audit-1", "org-1", "sso.consent_revocation_queued", tenantA),
      audit("audit-2", "org-2", "sso.consent_revocation_queued", tenantB),
      audit("audit-3", "org-2", "sso.consent_revoked", tenantB),
    );
    db.store.entra_directory_sync.push({
      organizationId: "org-1",
      lastSyncedAt: now,
      domainsSyncedAt: null,
    });

    const calls: Array<{ organizationId: string; azureTenantId: string; linkVerified: boolean }> =
      [];

    const result = await run(
      db,
      runEntraConsentCleanupSweep(
        {
          revokeEntraConsent: (input) =>
            Effect.sync(() => {
              calls.push(input);

              return { status: "revoked" as const, grantsRemoved: 2 };
            }),
        },
        now,
      ),
    );

    expect(calls).toEqual([
      { organizationId: "org-1", azureTenantId: tenantA, linkVerified: true },
    ]);
    expect(result.entraConsentPending).toBe(1);
    expect(result.entraConsentCompleted).toBe(1);
    expect(result.entraConsentFailed).toBe(0);
    expect(
      db.store.audit_log.find(
        (row) => row.action === "sso.consent_revoked" && row.organizationId === "org-1",
      )?.metadata,
    ).toMatchObject({ azureTenantId: tenantA, result: "revoked", grantsRemoved: 2 });
  });

  it("retries a newer queued entry when the terminal row predates it", async () => {
    const db = makeDb();
    const tenant = "eeeeeeee-eeee-eeee-eeee-eeeeeeeeeeee";
    const terminalAt = new Date(now.getTime() - 2 * DAY);
    const queuedAt = new Date(now.getTime() - DAY);

    db.store.audit_log.push(
      audit("audit-1", "org-1", "sso.consent_revoked", tenant, terminalAt),
      audit("audit-2", "org-1", "sso.consent_revocation_queued", tenant, queuedAt),
    );

    const calls: Array<{ organizationId: string; azureTenantId: string }> = [];

    const result = await run(
      db,
      runEntraConsentCleanupSweep(
        {
          revokeEntraConsent: (input) =>
            Effect.sync(() => {
              calls.push(input);

              return { status: "revoked" as const, grantsRemoved: 1 };
            }),
        },
        now,
      ),
    );

    expect(calls).toEqual([
      { organizationId: "org-1", azureTenantId: tenant, linkVerified: false },
    ]);
    expect(result.entraConsentPending).toBe(1);
    expect(result.entraConsentCompleted).toBe(1);
  });

  it("does not retry when the terminal row is newer than the queue entry", async () => {
    const db = makeDb();
    const tenant = "ffffffff-ffff-ffff-ffff-ffffffffffff";
    const queuedAt = new Date(now.getTime() - 2 * DAY);
    const terminalAt = new Date(now.getTime() - DAY);

    db.store.audit_log.push(
      audit("audit-1", "org-1", "sso.consent_revocation_queued", tenant, queuedAt),
      audit("audit-2", "org-1", "sso.consent_revoked", tenant, terminalAt),
    );

    const calls: unknown[] = [];
    const result = await run(
      db,
      runEntraConsentCleanupSweep(
        {
          revokeEntraConsent: (input) =>
            Effect.sync(() => {
              calls.push(input);

              return { status: "revoked" as const };
            }),
        },
        now,
      ),
    );

    expect(calls).toEqual([]);
    expect(result.entraConsentPending).toBe(0);
  });

  it("records a terminal skip when Graph is not configured", async () => {
    const db = makeDb();
    const tenant = "cccccccc-cccc-cccc-cccc-cccccccccccc";

    db.store.audit_log.push(
      audit(
        "audit-1",
        "org-1",
        "sso.consent_revocation_queued",
        tenant,
        new Date(now.getTime() - DAY),
      ),
    );

    const result = await run(db, runEntraConsentCleanupSweep({}, now));

    expect(result.entraConsentCompleted).toBe(1);
    expect(
      db.store.audit_log.find((row) => row.action === "sso.consent_revocation_skipped")?.metadata,
    ).toMatchObject({
      azureTenantId: tenant,
      result: "skipped",
      reason: "Microsoft Graph credentials are not configured.",
    });
  });

  it("ignores terminal entries outside the retry window", async () => {
    const db = makeDb();
    const tenant = "dddddddd-dddd-dddd-dddd-dddddddddddd";
    const old = new Date(now.getTime() - 30 * DAY);

    db.store.audit_log.push(
      audit("audit-1", "org-1", "sso.consent_revocation_queued", tenant, old),
    );

    const result = await run(db, runEntraConsentCleanupSweep({}, now));

    expect(result).toMatchObject({
      entraConsentPending: 0,
      entraConsentCompleted: 0,
      entraConsentFailed: 0,
    });
  });
});
