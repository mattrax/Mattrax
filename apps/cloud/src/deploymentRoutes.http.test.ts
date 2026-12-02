import { Effect, Layer } from "effect";
import { HttpRouter, HttpServer } from "effect/http";
import { describe, expect, it } from "vitest";
import { Db } from "@mattrax/enterprise-core";
import { EnterpriseAuth, EnterpriseUnauthorized } from "@mattrax/enterprise-domain";
import type { EnterpriseAuthResolved } from "@mattrax/enterprise-domain";
import { asFake } from "../../../packages/config/testing/recorder.ts";
import { makeDb } from "../../../packages/enterprise-api/tests/helpers.ts";
import { deploymentUpdateRoutes } from "./deploymentRoutes.js";
import { createDeploymentUpdateService } from "./deploymentUpdate.js";

const now = new Date("2026-11-30T00:00:00.000Z");

const organization = (id: string) => ({
  id,
  name: `Tenant ${id}`,
  slug: id,
  logo: null,
  displayName: null,
  supportEmail: null,
  brandColor: null,
  metadata: null,
  requireMfa: false,
  scriptsEnabled: true,
  stripeCustomerId: null,
  onboardingFollowUpSentAt: null,
  createdAt: now,
  updatedAt: now,
});

const member = (accountId: string, organizationId: string, customRoleId: string | null = null) => ({
  id: `member-${accountId}-${organizationId}`,
  organizationId,
  accountId,
  role: customRoleId ? "member" : "owner",
  customRoleId,
  createdAt: now,
  updatedAt: now,
});

const resolved = (id: string): EnterpriseAuthResolved => ({
  user: {
    id,
    name: "Owner",
    email: `${id}@example.com`,
    emailVerified: true,
    emailVerifiedBy: "mattrax",
    image: null,
    authRevision: "revision-1",
    defaultTenantId: null,
    totpEnabled: false,
    passkeyEnabled: false,
  },
});

const service = () =>
  createDeploymentUpdateService({
    current: () => "1.4.0",
    fetchImpl: async () =>
      Response.json({
        version: "1.5.0",
        releasedAt: "2026-11-30T00:00:00Z",
        notesUrl: "https://github.com/mattrax/Mattrax/releases/tag/v1.5.0",
        image: "ghcr.io/mattrax/mattrax:1.5.0",
      }),
  });

const authFor = (
  resolvedUser: EnterpriseAuthResolved | undefined,
  onRequest?: (request: Request | { readonly headers: unknown }) => void,
) =>
  asFake<EnterpriseAuth["Service"]>({
    requireUser: (request: Request | { readonly headers: unknown }) => {
      onRequest?.(request);

      return resolvedUser
        ? Effect.succeed(resolvedUser)
        : Effect.fail(new EnterpriseUnauthorized({ message: "no session" }));
    },
  });

const handle = async (input: {
  readonly disabled?: boolean;
  readonly auth: EnterpriseAuth["Service"];
  readonly db?: ReturnType<typeof makeDb>;
}) => {
  const routes = deploymentUpdateRoutes({
    disabled: input.disabled ?? false,
    service: service(),
  });
  const layer = Layer.mergeAll(...routes).pipe(
    Layer.provideMerge(Layer.succeed(Db, input.db ?? makeDb())),
    Layer.provideMerge(Layer.succeed(EnterpriseAuth, input.auth)),
    Layer.provide(HttpServer.layerServices),
  );

  return HttpRouter.toWebHandler(asFake<Layer.Layer<HttpRouter.HttpRouter>>(layer), {
    disableLogger: true,
  }).handler;
};

const seededDb = (
  options: {
    accountId?: string;
    withMembership?: boolean;
    customRolePermissions?: ReadonlyArray<string>;
  } = {},
) => {
  const accountId = options.accountId ?? "account-owner";
  const db = makeDb();

  db.store.organization.push(organization("tenant-1"));

  if (options.customRolePermissions) {
    db.store.tenant_role.push({
      id: "role-limited",
      organizationId: "tenant-1",
      name: "Limited",
      description: null,
      permissions: [...options.customRolePermissions],
      createdByAccountId: null,
      createdAt: now,
      updatedAt: now,
    });
  }

  if (options.withMembership !== false)
    db.store.member.push(
      member(accountId, "tenant-1", options.customRolePermissions ? "role-limited" : null),
    );

  return { db, accountId };
};

const url = "/api/deployment/update?tenantId=tenant-1";

describe("deployment update routes", () => {
  it("returns 401 without a session", async () => {
    const handler = await handle({ auth: authFor(undefined) });
    const response = await handler(new Request(`http://localhost${url}`));

    expect(response.status).toBe(401);
  });

  it("returns 403 when the role lacks tenant.read", async () => {
    const { db, accountId } = seededDb({ customRolePermissions: ["members.read"] });
    const handler = await handle({ db, auth: authFor(resolved(accountId)) });
    const response = await handler(new Request(`http://localhost${url}`));

    expect(response.status).toBe(403);
    expect(await response.json()).toMatchObject({ error: expect.stringContaining("tenant.read") });
  });

  it("returns 404 for a caller who is not a member", async () => {
    const { db, accountId } = seededDb({ withMembership: false });
    const handler = await handle({ db, auth: authFor(resolved(accountId)) });
    const response = await handler(new Request(`http://localhost${url}`));

    expect(response.status).toBe(404);
  });

  it("returns Retry-After once the manual check limit is exhausted", async () => {
    const { db, accountId } = seededDb({ accountId: "account-limit" });
    const handler = await handle({ db, auth: authFor(resolved(accountId)) });
    const check = () =>
      handler(
        new Request("http://localhost/api/deployment/update/check?tenantId=tenant-1", {
          method: "POST",
        }),
      );

    for (let index = 0; index < 10; index += 1) expect((await check()).status).toBe(200);

    const limited = await check();

    expect(limited.status).toBe(429);
    expect(Number(limited.headers.get("retry-after"))).toBeGreaterThan(0);
  });

  it("passes the real POST method to the CSRF-aware auth service", async () => {
    const { db, accountId } = seededDb({ accountId: "account-csrf" });
    let seen: Request | { readonly headers: unknown } | undefined;
    const handler = await handle({
      db,
      auth: authFor(resolved(accountId), (request) => {
        seen = request;
      }),
    });

    await handler(
      new Request("http://localhost/api/deployment/update/check?tenantId=tenant-1", {
        method: "POST",
      }),
    );

    expect(seen).toBeInstanceOf(Request);
    if (!(seen instanceof Request)) throw new Error("Expected the real Request");

    expect(seen.method).toBe("POST");
    expect(seen.url).toContain("/api/deployment/update/check");
  });

  it("hides both endpoints on hosted deployments", async () => {
    const handler = await handle({ disabled: true, auth: authFor(undefined) });

    expect((await handler(new Request(`http://localhost${url}`))).status).toBe(404);
    expect(
      (
        await handler(
          new Request("http://localhost/api/deployment/update/check?tenantId=tenant-1", {
            method: "POST",
          }),
        )
      ).status,
    ).toBe(404);
  });
});
