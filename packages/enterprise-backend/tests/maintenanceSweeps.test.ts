import { Effect } from "effect";
import { TestConsole } from "effect/testing";
import { beforeAll, describe, expect, it } from "vitest";
import { Db, R2 } from "@mattrax/enterprise-core";
import { makeEmailTransport } from "@mattrax/email";
import type { OutboundEmailMessage } from "@mattrax/email";
import { generateScepCa, sealCaPrivateKey } from "@mattrax/scep";
import {
  CREDENTIAL_ALERT_ACTION,
  runCredentialAlertSweep,
} from "../src/Tenant/sweeps/credentialAlerts.ts";
import { runAppleInventorySweep } from "../src/Tenant/sweeps/appleInventory.ts";
import { runArchiveRetentionSweep } from "../src/Tenant/sweeps/archiveRetention.ts";
import { runAuthSessionSweep } from "../src/Tenant/sweeps/authSessions.ts";
import { runBillingUsageSweep } from "../src/Tenant/sweeps/billing.ts";
import { runCommandSweep } from "../src/Tenant/sweeps/commands.ts";
import { runCredentialIssuanceSweep } from "../src/Tenant/sweeps/credentialIssuance.ts";
import { runDashboardReportSweep } from "../src/Tenant/sweeps/dashboardReports.ts";
import { runEmailOutboxSweep } from "../src/Tenant/sweeps/emailOutbox.ts";
import { runFleetMigrationSweep } from "../src/Tenant/sweeps/fleetMigrations.ts";
import { runGroupMembershipSweep } from "../src/Tenant/sweeps/groupMembership.ts";
import { runInvitationExpirySweep } from "../src/Tenant/sweeps/invitationExpiry.ts";
import { runRetentionSweep } from "../src/Tenant/sweeps/retention.ts";
import { runScepLifecycleSweep } from "../src/Tenant/sweeps/scepLifecycle.ts";
import { runServerCertificateSweep } from "../src/Tenant/sweeps/serverCertificate.ts";
import { runStaleDeviceSweep } from "../src/Tenant/sweeps/staleDevices.ts";
import { runVppSyncSweep, VPP_CLIENT_LOAD_FAILED } from "../src/Tenant/sweeps/vpp.ts";
import { runWebhookSweep } from "../src/Tenant/sweeps/webhooks.ts";
import { makeDb, makeOrganization, makeTestR2, runEffect } from "./helpers.js";
import { HttpClientTest } from "./httpClient.js";
import type { HttpClient } from "effect/http";

const DAY = 24 * 60 * 60 * 1000;
const now = new Date("2026-11-10T12:00:00.000Z");

const run = <A, E>(
  db: ReturnType<typeof makeDb>,
  effect: Effect.Effect<A, E, Db | R2 | HttpClient.HttpClient>,
) =>
  runEffect(
    effect.pipe(
      Effect.provideService(Db, db),
      Effect.provideService(R2, makeTestR2()),
      Effect.provide(HttpClientTest),
    ),
  );

const organization = (id = "org-1") => ({
  id,
  name: id,
  slug: id,
  createdAt: now,
  updatedAt: now,
});

const device = (
  id: string,
  overrides: Partial<{
    proto: string;
    status: string;
    serial: string;
    lastSeenAt: Date;
    enrolledAt: Date;
    applicationsUpdatedAt: Date | null;
  }> = {},
) => ({
  id,
  organizationId: "org-1",
  proto: "apple",
  status: "enrolled",
  name: id,
  enrolledAt: new Date(now.getTime() - 30 * DAY),
  lastSeenAt: now,
  ...overrides,
});

/** Seed a tenant whose only credential is an already-expired SCEP CA. */
const seedExpiredCa = async (db: ReturnType<typeof makeDb>) => {
  const ca = await Effect.runPromise(
    generateScepCa("org-1", {
      now: new Date(now.getTime() - 10 * DAY),
      lifetimeDays: 5,
    }),
  );

  db.store.organization.push(organization());
  db.store.scep_ca.push({
    id: 1,
    organizationId: "org-1",
    certPem: ca.certPem,
    privateKeyJwk: ca.privateKeyJwk,
    source: "generated",
    createdAt: new Date(now.getTime() - 10 * DAY),
    rotatedAt: null,
  });
};

// SCEP CA generation is RSA-heavy; warm the WebCrypto path once per file so the
// first SCEP-backed test does not inherit the setup cost.
beforeAll(async () => {
  await runEffect(generateScepCa("sweep-warmup", { now }));
});

describe("invitation expiry sweep", () => {
  it("expires only pending invitations whose window has closed", async () => {
    const db = makeDb();
    db.store.invitation.push(
      {
        id: "expired",
        organizationId: "org-1",
        email: "expired@example.com",
        role: "member",
        status: "pending",
        expiresAt: new Date(now.getTime() - DAY),
        createdAt: new Date(now.getTime() - 2 * DAY),
        updatedAt: new Date(now.getTime() - 2 * DAY),
      },
      {
        id: "fresh",
        organizationId: "org-1",
        email: "fresh@example.com",
        role: "member",
        status: "pending",
        expiresAt: new Date(now.getTime() + DAY),
        createdAt: now,
        updatedAt: now,
      },
    );

    const result = await run(db, runInvitationExpirySweep({ now }));

    expect(result.expiredInvitations).toBe(1);
    expect(db.store.invitation.find((row: any) => row.id === "expired").status).toBe("expired");
    expect(db.store.invitation.find((row: any) => row.id === "fresh").status).toBe("pending");
  });
});

describe("stale device sweep", () => {
  it("unenrolls stale devices and leaves fresh ones alone", async () => {
    const db = makeDb();
    db.store.device.push(
      device("stale", { lastSeenAt: new Date(now.getTime() - 40 * DAY) }),
      device("fresh"),
    );

    const result = await run(db, runStaleDeviceSweep({ now, staleDeviceDays: 30 }));

    expect(result.staleDevices).toBe(1);
    expect(db.store.device.find((row: any) => row.id === "stale").status).toBe("unenrolled");
    expect(db.store.device.find((row: any) => row.id === "fresh").status).toBe("enrolled");
  });

  it("writes one system audit row for each stale unenrollment", async () => {
    const db = makeDb();
    db.store.organization.push(organization());
    db.store.device.push(
      device("stale", { lastSeenAt: new Date(now.getTime() - 40 * DAY) }),
      device("fresh"),
    );

    await run(db, runStaleDeviceSweep({ now, staleDeviceDays: 30 }));

    const audits = db.store.audit_log.filter(
      (row: any) => row.action === "device.unenrolled" && row.organizationId === "org-1",
    );

    expect(audits).toHaveLength(1);
    expect(audits[0]).toMatchObject({
      organizationId: "org-1",
      actorAccountId: null,
      actorType: "system",
      targetType: "device",
      targetId: "stale",
      deviceId: "stale",
      metadata: { reason: "stale" },
    });

    // The transition is recorded once; a later run finds nothing enrolled to
    // unenroll and must not append a duplicate.
    await run(db, runStaleDeviceSweep({ now, staleDeviceDays: 30 }));
    expect(
      db.store.audit_log.filter(
        (row: any) => row.action === "device.unenrolled" && row.targetId === "stale",
      ),
    ).toHaveLength(1);
  });

  it("rolls the unenrollment back when its audit row cannot be written", async () => {
    const db = makeDb();
    db.store.organization.push(organization());
    db.store.device.push(device("stale", { lastSeenAt: new Date(now.getTime() - 40 * DAY) }));

    db.failNextWrite("insert", "audit_log");

    await expect(run(db, runStaleDeviceSweep({ now, staleDeviceDays: 30 }))).rejects.toThrow();

    // The status flip and its audit row commit together, so the device stays
    // enrolled and the next run retries instead of losing the transition.
    expect(db.store.device.find((row: any) => row.id === "stale").status).toBe("enrolled");
    expect(db.store.audit_log).toHaveLength(0);
  });
});

describe("auth session sweep", () => {
  it("deletes expired sessions and their descriptors", async () => {
    const db = makeDb();
    db.store.auth_sessions.push(
      { sessionId: "expired", expiresAt: now.getTime() - DAY },
      { sessionId: "live", expiresAt: now.getTime() + DAY },
    );
    db.store.account_session_context.push(
      { sessionId: "expired", accountId: "account-1" },
      { sessionId: "live", accountId: "account-1" },
    );

    const result = await run(db, runAuthSessionSweep({ now }));

    expect(result.expiredAuthSessions).toBe(1);
    expect(db.store.auth_sessions.map((row: any) => row.sessionId)).toEqual(["live"]);
    expect(db.store.account_session_context.map((row: any) => row.sessionId)).toEqual(["live"]);
  });
});

describe("retention sweep", () => {
  it("applies each configured window independently", async () => {
    const db = makeDb();
    const old = new Date(now.getTime() - 400 * DAY);
    const fresh = new Date(now.getTime() - 10 * DAY);

    db.store.audit_log.push(
      { id: "audit-old", organizationId: "org-1", createdAt: old },
      { id: "audit-fresh", organizationId: "org-1", createdAt: fresh },
    );
    db.store.account_audit_log.push(
      { id: "account-old", createdAt: old },
      { id: "account-fresh", createdAt: fresh },
    );
    db.store.approval_request.push(
      { id: "approval-old", status: "approved", updatedAt: old },
      { id: "approval-pending", status: "pending", updatedAt: old },
      { id: "approval-fresh", status: "rejected", updatedAt: fresh },
    );
    db.store.enrollment_attempt.push(
      { id: "attempt-old", createdAt: new Date(now.getTime() - 40 * DAY) },
      { id: "attempt-fresh", createdAt: fresh },
    );
    db.store.android_pubsub_message.push(
      { messageId: "message-old", receivedAt: new Date(now.getTime() - 40 * DAY) },
      { messageId: "message-fresh", receivedAt: fresh },
    );
    db.store.windows_failure.push(
      { id: "failure-old", createdAt: new Date(now.getTime() - 40 * DAY) },
      { id: "failure-fresh", createdAt: fresh },
    );
    db.store.organization.push(
      makeOrganization({
        id: "org-1",
        name: "Acme",
        slug: "acme",
        applicationUsageRetentionDays: 90,
      }),
    );
    db.store.application_usage_daily.push(
      {
        deviceId: "device-1",
        organizationId: "org-1",
        bundleId: "com.example.old",
        day: "2026-06-01",
        activeSeconds: 60,
        lastReportedAt: old,
      },
      {
        deviceId: "device-1",
        organizationId: "org-1",
        bundleId: "com.example.fresh",
        day: "2026-11-01",
        activeSeconds: 60,
        lastReportedAt: fresh,
      },
    );

    const result = await run(
      db,
      runRetentionSweep({
        now,
        auditRetentionDays: 365,
        approvalRetentionDays: 90,
        enrollmentAttemptRetentionDays: 30,
        androidPubSubRetentionDays: 30,
      }),
    );

    expect(result).toMatchObject({
      purgedAuditEntries: 1,
      purgedAccountAuditEntries: 1,
      purgedApprovalRequests: 1,
      purgedEnrollmentAttempts: 1,
      purgedAndroidPubSubMessages: 1,
      purgedWindowsFailures: 1,
      purgedApplicationUsageRows: 1,
    });
    expect(db.store.application_usage_daily.map((row: any) => row.bundleId)).toEqual([
      "com.example.fresh",
    ]);
    expect(db.store.approval_request.map((row: any) => row.id).sort()).toEqual([
      "approval-fresh",
      "approval-pending",
    ]);
  });
});

describe("SCEP lifecycle sweep", () => {
  const authSecret = "sweep-rotation-secret";

  it("rotates a due tenant CA without revoking issued identities", async () => {
    const db = makeDb();
    db.store.organization.push(organization());
    const previous = await Effect.runPromise(
      generateScepCa("org-1", {
        now: new Date(now.getTime() - 300 * DAY),
        lifetimeDays: 500,
      }),
    );

    db.store.scep_ca.push({
      id: 1,
      organizationId: "org-1",
      certPem: previous.certPem,
      privateKeyJwk: await sealCaPrivateKey(authSecret, previous.privateKeyJwk),
      source: "generated",
      createdAt: new Date(now.getTime() - 300 * DAY),
      rotatedAt: null,
    });
    db.store.scep_issued_certificate.push({
      serial: "s1",
      organizationId: "org-1",
      deviceId: "d1",
      notAfter: new Date(now.getTime() + 20 * DAY),
      revokedAt: null,
      createdAt: now,
    });

    const result = await run(db, runScepLifecycleSweep({ now, authSecret }));

    expect(result.scepCaRotated).toBe(1);
    expect(result.scepCaRotationFailed).toBe(0);
    expect(db.store.scep_ca[0].certPem).not.toBe(previous.certPem);
    expect(db.store.scep_ca_trust[0].certPem).toBe(previous.certPem);
    expect(db.store.scep_issued_certificate[0].revokedAt).toBeNull();
  });

  it("can be disabled for hosts that rotate out of band", async () => {
    const db = makeDb();
    db.store.scep_ca.push({ id: 1, organizationId: "org-1", certPem: "unchanged" });

    const result = await run(db, runScepLifecycleSweep({ now, scepCaRotation: false }));

    expect(result).toEqual({
      scepCaRotated: 0,
      scepCaRotationFailed: 0,
      purgedScepCaTrust: 0,
    });
    expect(db.store.scep_ca[0].certPem).toBe("unchanged");
  });
});

describe("server certificate sweep", () => {
  it("records a probe observation for issuance in the same run", async () => {
    const db = makeDb();
    const peer = {
      hostname: "e.mattrax.app",
      port: 443,
      subject: "CN=e.mattrax.app",
      issuer: "CN=Test CA",
      serialNumber: "2a",
      fingerprintSha256: "a".repeat(64),
      notBefore: new Date(now.getTime() - 30 * DAY),
      notAfter: new Date(now.getTime() + 60 * DAY),
      authorized: true,
      authorizationError: null,
      chainLength: 2,
    };

    const result = await run(
      db,
      runServerCertificateSweep({
        now,
        serverCertificateOrigin: "https://e.mattrax.app",
        serverCertificateProbe: () => Effect.succeed(peer),
      }),
    );

    expect(result.checked).toBe(true);
    expect(result.state?.expiresAt).toEqual(peer.notAfter.toISOString());
    expect(db.store.server_certificate_health).toHaveLength(1);
  });

  it("skips when no origin is configured", async () => {
    const db = makeDb();

    expect(await run(db, runServerCertificateSweep({ now }))).toEqual({
      checked: false,
      state: null,
    });
    expect(db.store.server_certificate_health).toHaveLength(0);
  });
});

describe("credential issuance sweep", () => {
  const authSecret = "sweep-issuance-secret";

  it("generates a missing SCEP CA for a tenant with active devices", async () => {
    const db = makeDb();
    db.store.organization.push(organization());
    db.store.device.push(device("device-1", { proto: "win" }));

    const result = await run(db, runCredentialIssuanceSweep({ now, authSecret }));

    expect(result.scepCasIssued).toBe(1);
    expect(db.store.scep_ca).toHaveLength(1);
    expect(db.store.scep_ca[0]).toMatchObject({ organizationId: "org-1" });
  });

  it("probes the origin itself when run without an observation", async () => {
    const db = makeDb();
    const requests: Array<unknown> = [];
    const peer = {
      hostname: "e.mattrax.app",
      port: 443,
      subject: null,
      issuer: null,
      serialNumber: null,
      fingerprintSha256: null,
      notBefore: null,
      notAfter: null,
      authorized: false,
      authorizationError: null,
      chainLength: 0,
    };

    const result = await run(
      db,
      runCredentialIssuanceSweep({
        now,
        authSecret,
        serverCertificateOrigin: "https://e.mattrax.app",
        serverCertificateProbe: () => Effect.succeed(peer),
        requestDomainCertificate: (input) => {
          requests.push(input);

          return Effect.void;
        },
      }),
    );

    expect(result.missingDomainCertificates).toBe(1);
    expect(result.domainCertificateRequests).toBe(1);
    expect(requests).toHaveLength(1);
    expect(db.store.server_certificate_health).toHaveLength(1);
  });

  it("can be disabled without touching credentials", async () => {
    const db = makeDb();
    db.store.organization.push(organization());
    db.store.device.push(device("device-1", { proto: "win" }));

    const result = await run(
      db,
      runCredentialIssuanceSweep({ now, authSecret, credentialIssuance: false }),
    );

    expect(result.scepCasIssued).toBe(0);
    expect(db.store.scep_ca).toHaveLength(0);
  });
});

describe("credential alert sweep", () => {
  it("writes one alert per tenant per threshold per UTC day and notifies once", async () => {
    const db = makeDb();
    await seedExpiredCa(db);
    const notified: Array<string> = [];

    const first = await run(
      db,
      runCredentialAlertSweep({
        now,
        notifyCredentialExpiry: (notification) => {
          notified.push(notification.threshold);

          return Effect.void;
        },
      }),
    );

    expect(first.credentialAlerts).toBe(1);
    expect(
      db.store.audit_log.filter((row: any) => row.action === CREDENTIAL_ALERT_ACTION),
    ).toHaveLength(1);
    expect(notified).toEqual(["expired"]);

    // The audit row is the dedupe store, so a later run on the same day does
    // not write or notify again.
    const second = await run(
      db,
      runCredentialAlertSweep({
        now: new Date(now.getTime() + 60_000),
        notifyCredentialExpiry: (notification) => {
          notified.push(notification.threshold);

          return Effect.void;
        },
      }),
    );

    expect(second.credentialAlerts).toBe(0);
    expect(
      db.store.audit_log.filter((row: any) => row.action === CREDENTIAL_ALERT_ACTION),
    ).toHaveLength(1);
    expect(notified).toEqual(["expired"]);
  });

  it("swallows a notifier failure after writing the audit alert", async () => {
    const db = makeDb();
    await seedExpiredCa(db);

    const result = await run(
      db,
      runCredentialAlertSweep({
        now,
        notifyCredentialExpiry: () => Effect.fail(new Error("mail transport down")),
      }),
    );

    expect(result.credentialAlerts).toBe(1);
    expect(
      db.store.audit_log.filter((row: any) => row.action === CREDENTIAL_ALERT_ACTION),
    ).toHaveLength(1);
  });

  it("can be disabled without writing alerts", async () => {
    const db = makeDb();
    db.store.organization.push(organization());

    const result = await run(db, runCredentialAlertSweep({ now, credentialAlerts: false }));

    expect(result.credentialAlerts).toBe(0);
    expect(db.store.audit_log).toHaveLength(0);
  });
});

describe("dashboard report sweep", () => {
  it("queues due reports and prunes old run history without another sweep", async () => {
    const db = makeDb({
      dashboard: [
        {
          id: "dash-1",
          organizationId: "org-1",
          name: "Fleet digest",
          description: null,
          isDefault: true,
          createdByAccountId: null,
          createdAt: now,
          updatedAt: now,
        },
      ],
      dashboard_report: [
        {
          id: "report-1",
          organizationId: "org-1",
          dashboardId: "dash-1",
          name: "Weekly fleet",
          frequency: "daily",
          hourUtc: 7,
          format: "csv",
          enabled: true,
          memberAccountIds: [],
          externalEmails: ["ops@example.com"],
          createdByAccountId: null,
          lastPeriod: null,
          lastRunAt: null,
          nextRunAt: null,
          createdAt: now,
          updatedAt: now,
        },
      ],
    });
    const sent: OutboundEmailMessage[] = [];
    const email = makeEmailTransport(async (message) => {
      sent.push(message);
    });

    const result = await run(
      db,
      runDashboardReportSweep({
        now,
        email,
        reportEmailFrom: { name: "Acme", email: "ops@example.com" },
      }),
    );

    expect(result.reportsQueued).toBe(1);
    expect(result.reportsFailed).toBe(0);
    expect(db.store.email_outbox).toHaveLength(1);
    expect(sent).toHaveLength(0);
  });
});

describe("email outbox sweep", () => {
  it("delivers queued mail and prunes delivered rows", async () => {
    const db = makeDb();
    const message = {
      to: "invitee@example.com",
      from: { name: "Acme", email: "hello@example.com" },
      subject: "Join Acme",
      text: "Accept the invitation",
      html: "<p>Accept the invitation</p>",
    };
    db.store.email_outbox.push({
      id: "outbox-1",
      organizationId: "org-1",
      subjectAccountId: null,
      recipient: "invitee@example.com",
      template: "invitation",
      dedupeKey: "invitation:inv-1:1",
      payload: message,
      status: "pending",
      attempts: 0,
      nextAttemptAt: now,
      claimedAt: null,
      lastError: null,
      createdAt: now,
      sentAt: null,
    });
    const sent: string[] = [];
    const email = makeEmailTransport(async () => {
      sent.push("sent");
    });

    const result = await run(db, runEmailOutboxSweep({ now, email }));

    expect(result.emailOutboxSent).toBe(1);
    expect(sent).toHaveLength(1);
    expect(db.store.email_outbox[0]).toMatchObject({ status: "sent" });
  });

  it("records a retry when the provider fails", async () => {
    const db = makeDb();
    const message = {
      to: "invitee@example.com",
      from: { name: "Acme", email: "hello@example.com" },
      subject: "Join Acme",
      text: "Accept the invitation",
      html: "<p>Accept the invitation</p>",
    };
    db.store.email_outbox.push({
      id: "outbox-1",
      organizationId: "org-1",
      subjectAccountId: null,
      recipient: "invitee@example.com",
      template: "invitation",
      dedupeKey: "invitation:inv-1:1",
      payload: message,
      status: "pending",
      attempts: 0,
      nextAttemptAt: now,
      claimedAt: null,
      lastError: null,
      createdAt: now,
      sentAt: null,
    });
    const email = makeEmailTransport(async () => {
      throw new Error("provider down");
    });

    const result = await run(db, runEmailOutboxSweep({ now, email }));

    expect(result.emailOutboxSent).toBe(0);
    expect(result.emailOutboxRetried).toBe(1);
    expect(db.store.email_outbox[0]).toMatchObject({ status: "pending", attempts: 1 });
  });
});

describe("webhook sweep", () => {
  it("prunes delivery history by age", async () => {
    const db = makeDb();
    db.store.webhook_delivery.push(
      { id: "old", createdAt: new Date(now.getTime() - 31 * DAY) },
      { id: "fresh", createdAt: new Date(now.getTime() - 2 * DAY) },
    );

    const result = await run(db, runWebhookSweep({ now, webhookRetry: false }));

    expect(result.purgedWebhookDeliveries).toBe(1);
    expect(db.store.webhook_delivery.map((row: any) => row.id)).toEqual(["fresh"]);
  });
});

describe("group membership sweep", () => {
  it("recomputes dynamic membership for each tenant", async () => {
    const db = makeDb();
    db.store.organization.push(organization());
    db.store.device.push(device("device-1", { lastSeenAt: new Date(now.getTime() - 20 * DAY) }));
    db.store.enterprise_group.push({
      id: "group-1",
      organizationId: "org-1",
      name: "Stale Macs",
      notes: null,
      kind: "dynamic",
      rules: { version: 1, all: [{ field: "staleDays", op: "gte", value: 14 }] },
      lastEvaluatedAt: null,
      createdAt: now,
      updatedAt: now,
    });

    const result = await run(db, runGroupMembershipSweep({ now, directoryGroups: false }));

    expect(result.dynamicGroupsEvaluated).toBe(1);
    expect(db.store.group_device).toEqual([
      { groupId: "group-1", deviceId: "device-1", source: "dynamic" },
    ]);
  });
});

describe("Apple inventory sweep", () => {
  it("queues an installed-application refresh", async () => {
    const db = makeDb();
    db.store.device.push(device("never-reported", { applicationsUpdatedAt: null }));

    const result = await run(db, runAppleInventorySweep({ now }));

    expect(result.applicationInventoryRefreshes).toBe(1);
    expect(db.store.device_command[0]).toMatchObject({
      organizationId: "org-1",
      deviceId: "never-reported",
      requestType: "InstalledApplicationList",
    });
  });
});

describe("Apps and Books sweep", () => {
  it("logs and skips when the client chunk cannot be loaded", async () => {
    const db = makeDb();
    const outcome = await Effect.runPromise(
      Effect.gen(function* () {
        const result = yield* runVppSyncSweep({
          now,
          vppSync: true,
          authSecret: "sweep-vpp-secret",
          vppClientLoader: () => Promise.reject(new Error("chunk load failed")),
        }).pipe(Effect.provideService(Db, db), Effect.provide(HttpClientTest));
        const logs = yield* TestConsole.logLines;
        const errors = yield* TestConsole.errorLines;

        return {
          result,
          lines: [...logs, ...errors].map((entry) =>
            typeof entry === "string" ? entry : JSON.stringify(entry),
          ),
        };
      }).pipe(Effect.provide(TestConsole.layer)),
    );

    expect(outcome.result).toEqual({ vppSynced: 0, vppFailed: 0 });
    expect(outcome.lines.some((line) => line.includes(VPP_CLIENT_LOAD_FAILED))).toBe(true);
  });
});

describe("command sweep", () => {
  it("applies generic and Windows retention in order", async () => {
    const db = makeDb();
    const command = (id: string, ageDays: number, requestType: string, status = "sent") => ({
      id,
      organizationId: "org-1",
      deviceId: "device-1",
      requestType,
      payload: null,
      status,
      dedupeKey: null,
      expiresAt: null,
      resultStatus: null,
      resultDetail: null,
      createdAt: new Date(now.getTime() - ageDays * DAY),
      updatedAt: new Date(now.getTime() - ageDays * DAY),
    });

    db.store.device_command.push(
      command("terminal", 120, "DeviceLock", "succeeded"),
      command("windows-policy", 60, "WindowsPolicyReplace"),
      command("fresh", 1, "WindowsPolicyReplace"),
    );

    const result = await run(db, runCommandSweep({ now }));

    expect(result.purgedCommands).toBe(1);
    expect(result.purgedWindowsCommands).toBe(1);
    expect(db.store.device_command.map((row: any) => row.id)).toEqual(["fresh"]);
  });
});

describe("fleet migration sweep", () => {
  it("marks a returned device enrolled and a silent one stuck", async () => {
    const db = makeDb();
    const issuedAt = new Date(now.getTime() - 10 * DAY);
    db.store.organization.push(organization());
    db.store.fleet_migration.push({
      id: "migration-1",
      organizationId: "org-1",
      name: "Leaving Jamf",
      sourceMdm: "jamf",
      platforms: ["apple"],
      groupId: null,
      stuckAfterDays: 7,
      createdByAccountId: null,
      createdAt: issuedAt,
      updatedAt: issuedAt,
    });
    db.store.fleet_migration_device.push(
      {
        id: "entry-returned",
        organizationId: "org-1",
        migrationId: "migration-1",
        serial: "C02RETURN",
        platform: "apple",
        status: "unenrol-issued",
        deviceId: null,
        executionId: null,
        unenrolIssuedAt: issuedAt,
        awaitingEnrolmentAt: null,
        enrolledAt: null,
        confirmedAt: null,
        stuckAt: null,
        confirmedByAccountId: null,
        lastEvidence: null,
        createdAt: issuedAt,
        updatedAt: issuedAt,
      },
      {
        id: "entry-silent",
        organizationId: "org-1",
        migrationId: "migration-1",
        serial: "C02SILENT",
        platform: "apple",
        status: "unenrol-issued",
        deviceId: null,
        executionId: null,
        unenrolIssuedAt: issuedAt,
        awaitingEnrolmentAt: null,
        enrolledAt: null,
        confirmedAt: null,
        stuckAt: null,
        confirmedByAccountId: null,
        lastEvidence: null,
        createdAt: issuedAt,
        updatedAt: issuedAt,
      },
    );
    db.store.device.push(
      device("returned-device", {
        serial: "C02RETURN",
        enrolledAt: new Date(now.getTime() - DAY),
      }),
    );

    const result = await run(db, runFleetMigrationSweep({ now }));

    expect(result).toEqual({ migrationDevicesEnrolled: 1, migrationDevicesStuck: 1 });
    expect(
      db.store.fleet_migration_device.find((row: any) => row.id === "entry-returned"),
    ).toMatchObject({ status: "enrolled", deviceId: "returned-device" });
    expect(
      db.store.fleet_migration_device.find((row: any) => row.id === "entry-silent"),
    ).toMatchObject({ status: "stuck" });
  });

  it("runs independently on an empty fleet", async () => {
    const db = makeDb();

    expect(await run(db, runFleetMigrationSweep({ now }))).toEqual({
      migrationDevicesEnrolled: 0,
      migrationDevicesStuck: 0,
    });
  });
});

describe("archive retention sweep", () => {
  it("prunes expired handover archives without storage", async () => {
    const db = makeDb();
    db.store.device_handover_archive.push(
      {
        id: "expired",
        organizationId: "org-1",
        r2Key: "handovers/org-1/expired.json",
        expiresAt: new Date(now.getTime() - DAY),
        downloadedAt: null,
      },
      {
        id: "live",
        organizationId: "org-1",
        r2Key: "handovers/org-1/live.json",
        expiresAt: new Date(now.getTime() + DAY),
        downloadedAt: null,
      },
    );

    const result = await run(db, runArchiveRetentionSweep({ now }));

    expect(result.purgedHandoverArchives).toBe(1);
    expect(db.store.device_handover_archive.map((row: any) => row.id)).toEqual(["live"]);
  });
});

describe("billing usage sweep", () => {
  it("reports one snapshot per tenant and counts accepted reports", async () => {
    const db = makeDb();
    db.store.organization.push(organization());
    db.store.device.push(device("device-1"), device("device-2", { status: "unenrolled" }));
    const reports: Array<unknown> = [];

    const result = await run(
      db,
      runBillingUsageSweep({
        billing: {
          reportUsage: (input) => {
            reports.push(input);

            return Effect.void;
          },
        },
      }),
    );

    expect(result).toEqual({ billingUsageReported: 1, billingUsageFailed: 0 });
    expect(reports).toEqual([
      { organizationId: "org-1", deviceCount: 1, devicesUsed: 2, tenantCount: 0 },
    ]);
  });

  it("counts a rejected snapshot without aborting the sweep", async () => {
    const db = makeDb();
    db.store.organization.push(organization());
    db.store.device.push(device("device-1"));

    const result = await run(
      db,
      runBillingUsageSweep({
        billing: {
          reportUsage: () => Effect.fail(new Error("billing service unavailable")),
        },
      }),
    );

    expect(result).toEqual({ billingUsageReported: 0, billingUsageFailed: 1 });
  });
});
