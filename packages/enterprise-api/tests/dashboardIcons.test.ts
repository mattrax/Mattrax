import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import { EnterpriseUnauthorized } from "@mattrax/enterprise-domain";
import { createEnterpriseService } from "@mattrax/enterprise-api";
import {
  makeDb,
  makeTestEnterpriseConfig,
  makeTestR2,
  request,
  runEffect,
  schema,
} from "./helpers.js";

const origin = "https://enterprise.test";
const headers = { cookie: "mattrax_session=test" };
const timestamp = new Date("2026-12-01T00:00:00.000Z");

const makeContext = () => {
  const db = makeDb();
  const owner = {
    id: "user-1",
    name: "Owner",
    email: "owner@example.com",
    emailVerified: true,
    image: null,
    createdAt: timestamp,
    updatedAt: timestamp,
  };

  db.store.account.push(owner);

  const auth = {
    requireUser: (input: any) => {
      const inputHeaders =
        input instanceof Request ? Object.fromEntries(input.headers) : input.headers;

      return inputHeaders.cookie
        ? Effect.succeed({ user: owner })
        : Effect.fail(new EnterpriseUnauthorized({ message: "Unauthenticated" }));
    },
    listApiTokens: () => Effect.succeed({ tokens: [] }),
    createApiToken: () => Effect.die("not used"),
    revokeApiToken: () => Effect.succeed({ status: "ok" }),
    requestEmailChange: () => Effect.succeed({ status: "ok" }),
    requireStepUp: () => Effect.void,
    verifyEmailChange: () => Effect.succeed({ status: "ok" }),
  };

  const service = createEnterpriseService(
    makeTestEnterpriseConfig({
      db,
      schema,
      origin,
      r2: makeTestR2(),
      auth: auth as any,
      authSecret: "sidebar-preference-test-secret",
    }),
  );

  return { db, service };
};

const createTenant = async (context: ReturnType<typeof makeContext>) =>
  runEffect(context.service.createTenant(request(headers), { name: "Acme", slug: "acme" }));

const createDashboard = async (
  context: ReturnType<typeof makeContext>,
  tenantId: string,
  name = "Operations",
) => runEffect(context.service.createDashboard(request(headers), tenantId, { name }));

describe("dashboard icon persistence", () => {
  it("round-trips a preset through create and patch, even when iconUrl is sent", async () => {
    const context = makeContext();
    const tenant = await createTenant(context);
    const created = await createDashboard(context, tenant.id);

    await runEffect(
      context.service.patchDashboard(request(headers), tenant.id, created.id, {
        icon: "school",
        iconUrl: null,
      }),
    );

    const updated = await runEffect(
      context.service.getDashboard(request(headers), tenant.id, created.id),
    );

    expect(updated.icon).toBe("school");
    expect(updated.iconUrl).toBeNull();
  });

  it("lets an upload clear the preset and save a custom image", async () => {
    const context = makeContext();
    const tenant = await createTenant(context);
    const created = await createDashboard(context, tenant.id);
    const image = "data:image/png;base64,iVBORw0KGgo=";

    await runEffect(
      context.service.patchDashboard(request(headers), tenant.id, created.id, {
        icon: null,
        iconUrl: image,
      }),
    );

    const updated = await runEffect(
      context.service.getDashboard(request(headers), tenant.id, created.id),
    );

    expect(updated.icon).toBeNull();
    expect(updated.iconUrl).toBe(image);
  });
});
