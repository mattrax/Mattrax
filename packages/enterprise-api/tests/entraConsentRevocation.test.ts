import { describe, expect, it } from "vitest";
import { Effect } from "effect";
import { HttpClient } from "effect/http";
import {
  AzureGraph,
  AzureGraphConsentRequired,
  AzureGraphConsentRevocationFailed,
} from "@mattrax/azure-graph";
import type { BackgroundDeliveryService } from "@mattrax/mdm-core";
import { createEnterpriseService } from "@mattrax/enterprise-api";
import { makeDb, request, schema, makeTestR2, makeTestEnterpriseConfig } from "./helpers.js";

const origin = "https://enterprise.test";

const previousTenantId = "22222222-2222-2222-2222-222222222222";

type Revocation = {
  servicePrincipalId: string | null;
  grantsRemoved: number;
};

type RevocationEffect = Effect.Effect<
  Revocation,
  AzureGraphConsentRequired | AzureGraphConsentRevocationFailed
>;

/** Fake Graph port with recorded calls, provided through the Effect context. */
const revokingGraph = (result: RevocationEffect) => {
  const calls: Array<string> = [];
  // SAFETY: these tests only reach revokeDelegatedConsent; the fake omits the
  // rest of the Graph surface, which the handler never calls here.
  const graph = AzureGraph.of({
    revokeDelegatedConsent: (tenantId: string) => {
      calls.push(tenantId);

      return result;
    },
  } as never);

  return { calls, graph };
};

const httpClient = HttpClient.make(() =>
  Effect.die(new Error("unexpected HTTP request in consent revocation test")),
);

const withGraph = <A, E, R>(effect: Effect.Effect<A, E, R>, graph?: AzureGraph["Service"]) =>
  Effect.runPromise(
    Effect.provideService(
      graph ? Effect.provideService(effect, AzureGraph, graph) : effect,
      HttpClient.HttpClient,
      httpClient,
    ) as Effect.Effect<A, E, never>,
  );

/**
 * A host-owned queue stand-in. Enqueue records the job and returns immediately,
 * so a test can prove the settings response does not wait for Graph and then
 * drain the work deterministically.
 */
const makeQueue = () => {
  const jobs: Array<{ name: string; effect: Effect.Effect<void, unknown> }> = [];

  const service: BackgroundDeliveryService = {
    enqueue: (name, effect) =>
      Effect.sync(() => {
        jobs.push({ name, effect });

        return true;
      }),
    workerCount: Effect.succeed(0),
  };

  return { service, jobs };
};

const drain = async (
  queue: ReturnType<typeof makeQueue>,
  graph: AzureGraph["Service"] | undefined,
) => {
  for (const job of queue.jobs.splice(0)) await withGraph(job.effect, graph);
};

const makeContext = (
  options: {
    /** Omit the SSO row to exercise the "never linked" path. */
    linkedTenantId?: string | null;
    /** Skip the sync row that proves the link worked. */
    verified?: boolean;
    timeoutMs?: number;
  } = {},
) => {
  const db = makeDb();
  const now = new Date();

  db.store.account.push({
    id: "user-1",
    name: "Owner",
    email: "owner@example.com",
    emailVerified: true,
    image: null,
    totpEnabled: true,
    createdAt: now,
    updatedAt: now,
  });
  db.store.organization.push({
    id: "org-1",
    name: "Acme",
    slug: "acme",
    requireMfa: false,
    createdAt: now,
    updatedAt: now,
  });
  db.store.member.push({
    id: "member-1",
    organizationId: "org-1",
    accountId: "user-1",
    role: "owner",
    createdAt: now,
    updatedAt: now,
  });

  const linkedTenantId =
    options.linkedTenantId === undefined ? previousTenantId : options.linkedTenantId;

  if (linkedTenantId)
    db.store.sso_config.push({
      organizationId: "org-1",
      enabled: true,
      azureTenantId: linkedTenantId,
      autoProvision: true,
      requireMfa: false,
      createdAt: now,
      updatedAt: now,
    });

  if (linkedTenantId && options.verified !== false)
    db.store.entra_directory_sync.push({
      organizationId: "org-1",
      enabled: true,
      status: "idle",
      lastSyncedAt: now,
      domainsSyncedAt: null,
      syncIntervalMinutes: 0,
      createdAt: now,
      updatedAt: now,
    });

  const auth = {
    requireUser: () => Effect.succeed({ user: db.store.account[0] }),
    requireStepUp: () => Effect.void,
  };

  const queue = makeQueue();

  const service = createEnterpriseService(
    makeTestEnterpriseConfig({
      db,
      schema,
      origin,
      // SAFETY: this test never reaches R2; the service only stores the binding.
      r2: makeTestR2(),
      // SAFETY: the fake only implements the auth methods this test exercises.
      auth: auth as any,
      authSecret: "enterprise-test-secret",
      azureClientId: "client-id",
      entraConsentRevocationTimeoutMs: options.timeoutMs,
      backgroundDelivery: queue.service,
    }),
  );

  return { db, service, headers: { cookie: "mattrax_session=test" }, queue };
};

describe("Entra consent revocation on unlink", () => {
  it("revokes delegated consent after the local unlink and records it", async () => {
    const { calls, graph } = revokingGraph(
      Effect.succeed<Revocation>({ servicePrincipalId: "sp-1", grantsRemoved: 2 }),
    );

    const { db, service, headers, queue } = makeContext();

    const result = await withGraph(
      service.patchSsoConfig(request(headers), "org-1", {
        enabled: false,
        azureTenantId: null,
      }),
      graph,
    );

    // The response is produced before Graph is contacted.
    expect(calls).toEqual([]);
    expect(result).toMatchObject({
      enabled: false,
      azureTenantId: null,
      consentRevocation: { status: "pending" },
    });
    expect(db.store.sso_config[0]).toMatchObject({ enabled: false, azureTenantId: null });
    expect(queue.jobs.map((job) => job.name)).toEqual(["sso.consent-revocation"]);
    expect(
      db.store.audit_log.find((entry) => entry.action === "sso.consent_revocation_queued")
        ?.metadata,
    ).toMatchObject({ azureTenantId: previousTenantId, result: "pending" });

    await drain(queue, graph);

    expect(calls).toEqual([previousTenantId]);

    const audit = db.store.audit_log.find((entry) => entry.action === "sso.consent_revoked");
    expect(audit?.metadata).toMatchObject({
      azureTenantId: previousTenantId,
      result: "revoked",
      grantsRemoved: 2,
      servicePrincipalFound: true,
    });
    expect(JSON.stringify(audit)).not.toContain("token");
  });

  it("treats consent that was already removed as a successful revocation", async () => {
    const { graph } = revokingGraph(Effect.succeed({ servicePrincipalId: null, grantsRemoved: 0 }));
    const { db, service, headers, queue } = makeContext();

    const result = await withGraph(
      service.patchSsoConfig(request(headers), "org-1", {
        enabled: false,
        azureTenantId: null,
      }),
      graph,
    );

    expect(result.consentRevocation).toMatchObject({ status: "pending" });

    await drain(queue, graph);

    expect(
      db.store.audit_log.find((entry) => entry.action === "sso.consent_revoked")?.metadata,
    ).toMatchObject({ result: "revoked", grantsRemoved: 0 });
  });

  it("keeps the unlink when Graph fails and reports a short reason", async () => {
    const { graph } = revokingGraph(
      Effect.fail(
        new AzureGraphConsentRequired({
          message: "Microsoft Graph request to /oauth2PermissionGrants requires admin consent",
          status: 403,
        }),
      ),
    );
    const { db, service, headers, queue } = makeContext();

    const result = await withGraph(
      service.patchSsoConfig(request(headers), "org-1", {
        enabled: false,
        azureTenantId: null,
      }),
      graph,
    );

    expect(db.store.sso_config[0]).toMatchObject({ enabled: false, azureTenantId: null });
    expect(result).toMatchObject({
      azureTenantId: null,
      consentRevocation: { status: "pending" },
    });

    await drain(queue, graph);

    const audit = db.store.audit_log.find(
      (entry) => entry.action === "sso.consent_revocation_failed",
    );

    expect(audit?.metadata).toMatchObject({
      azureTenantId: previousTenantId,
      result: "failed",
      httpStatus: 403,
      message: "Microsoft Graph request to /oauth2PermissionGrants requires admin consent",
    });
  });

  it("skips revocation when no Graph credentials are configured", async () => {
    const { db, service, headers } = makeContext();

    const result = await withGraph(
      service.patchSsoConfig(request(headers), "org-1", {
        enabled: false,
        azureTenantId: null,
      }),
    );

    expect(db.store.sso_config[0]).toMatchObject({ enabled: false, azureTenantId: null });
    expect(result.consentRevocation).toEqual({
      status: "skipped",
      reason: "Microsoft Graph credentials are not configured.",
    });

    const audit = db.store.audit_log.find(
      (entry) => entry.action === "sso.consent_revocation_skipped",
    );

    expect(audit?.metadata).toMatchObject({ azureTenantId: previousTenantId, result: "skipped" });
  });

  it("does not touch consent when the linked tenant is unchanged", async () => {
    const { calls, graph } = revokingGraph(
      Effect.succeed<Revocation>({ servicePrincipalId: "sp-1", grantsRemoved: 1 }),
    );

    const { service, headers } = makeContext();

    const result = await withGraph(
      service.patchSsoConfig(request(headers), "org-1", { autoProvision: false }),
      graph,
    );

    expect(calls).toEqual([]);
    expect(result.consentRevocation).toBeUndefined();
  });

  it("does not revoke consent when no Entra tenant was ever linked", async () => {
    const { calls, graph } = revokingGraph(
      Effect.succeed<Revocation>({ servicePrincipalId: null, grantsRemoved: 0 }),
    );

    const { service, headers } = makeContext({ linkedTenantId: null });

    const result = await withGraph(
      service.patchSsoConfig(request(headers), "org-1", { enabled: false }),
      graph,
    );

    expect(calls).toEqual([]);
    expect(result.consentRevocation).toBeUndefined();
  });

  it("skips revocation when the link was never verified", async () => {
    const { calls, graph } = revokingGraph(
      Effect.succeed<Revocation>({ servicePrincipalId: "sp-1", grantsRemoved: 1 }),
    );

    const { db, service, headers } = makeContext({ verified: false });

    const result = await withGraph(
      service.patchSsoConfig(request(headers), "org-1", {
        enabled: false,
        azureTenantId: null,
      }),
      graph,
    );

    expect(calls).toEqual([]);
    expect(db.store.sso_config[0]).toMatchObject({ enabled: false, azureTenantId: null });
    expect(result.consentRevocation).toEqual({
      status: "skipped",
      reason: "The Entra link was never verified by a successful sync or sign-in.",
    });

    const audit = db.store.audit_log.find(
      (entry) => entry.action === "sso.consent_revocation_skipped",
    );

    expect(audit?.metadata).toMatchObject({
      azureTenantId: previousTenantId,
      result: "skipped",
      reason: "The Entra link was never verified by a successful sync or sign-in.",
    });
  });

  it("does not revoke consent when only the tenant-id casing changes", async () => {
    const { calls, graph } = revokingGraph(
      Effect.succeed<Revocation>({ servicePrincipalId: "sp-1", grantsRemoved: 1 }),
    );

    const { db, service, headers } = makeContext();

    const result = await withGraph(
      service.patchSsoConfig(request(headers), "org-1", {
        azureTenantId: previousTenantId.toUpperCase(),
      }),
      graph,
    );

    expect(calls).toEqual([]);
    expect(result.consentRevocation).toBeUndefined();
    expect(result.azureTenantId).toBe(previousTenantId);
    expect(db.store.sso_config[0].azureTenantId).toBe(previousTenantId);
  });

  it("times out Graph and still returns the committed unlink", async () => {
    const { graph } = revokingGraph(Effect.never);
    const { db, service, headers, queue } = makeContext({ timeoutMs: 20 });

    const result = await withGraph(
      service.patchSsoConfig(request(headers), "org-1", {
        enabled: false,
        azureTenantId: null,
      }),
      graph,
    );

    expect(db.store.sso_config[0]).toMatchObject({ enabled: false, azureTenantId: null });
    expect(result.consentRevocation).toMatchObject({ status: "pending" });

    await drain(queue, graph);

    expect(
      db.store.audit_log.find((entry) => entry.action === "sso.consent_revocation_failed")
        ?.metadata,
    ).toMatchObject({
      result: "failed",
      message: "Microsoft Graph did not respond in time.",
      grantsRemoved: 0,
    });
  });

  it("reports grants already removed when a later delete fails", async () => {
    const { graph } = revokingGraph(
      Effect.fail(
        new AzureGraphConsentRevocationFailed({
          message: "Failed to remove delegated consent after 3 grants: HTTP 500",
          servicePrincipalId: "sp-1",
          grantsRemoved: 3,
          phase: "delete",
          resourceId: "grant-4",
          status: 500,
        }),
      ),
    );
    const { db, service, headers, queue } = makeContext();

    const result = await withGraph(
      service.patchSsoConfig(request(headers), "org-1", {
        enabled: false,
        azureTenantId: null,
      }),
      graph,
    );

    expect(result.consentRevocation).toMatchObject({ status: "pending" });

    await drain(queue, graph);

    const audit = db.store.audit_log.find(
      (entry) => entry.action === "sso.consent_revocation_failed",
    );

    expect(audit?.metadata).toMatchObject({
      result: "failed",
      httpStatus: 500,
      grantsRemoved: 3,
    });
  });

  it("clears stale directory identity links when the Entra tenant changes", async () => {
    const { graph } = revokingGraph(
      Effect.succeed<Revocation>({ servicePrincipalId: null, grantsRemoved: 0 }),
    );
    const { db, service, headers } = makeContext();
    const now = new Date();

    db.store.sso_identity.push({
      organizationId: "org-1",
      objectId: "old-object",
      accountId: "user-1",
      createdAt: now,
    });
    db.store.sso_domain.push({
      domain: "acme.test",
      organizationId: "org-1",
      source: "entra",
      isVerified: true,
      verifiedAt: now,
      createdAt: now,
      updatedAt: now,
    });

    await withGraph(
      service.patchSsoConfig(request(headers), "org-1", {
        azureTenantId: "33333333-3333-3333-3333-333333333333",
      }),
      graph,
    );

    // An identity linked to the previous IdP must not satisfy directory
    // enrollment (or sign-in) against the new one.
    expect(db.store.sso_identity).toHaveLength(0);
    expect(db.store.sso_domain).toHaveLength(0);
  });
});
