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

describe("sidebar preference service", () => {
  it("round-trips a per-member layout with a pinned dashboard", async () => {
    const context = makeContext();
    const tenant = await createTenant(context);
    const dashboard = await createDashboard(context, tenant.id);

    const saved = await runEffect(
      context.service.saveSidebarPreference(request(headers), tenant.id, {
        order: ["overview", "devices", "users"],
        pinned: ["section:policies", `dashboard:${dashboard.id}`],
      }),
    );

    expect(saved.preference).toEqual({
      order: ["overview", "devices", "users"],
      pinned: ["section:policies", `dashboard:${dashboard.id}`],
    });
    expect(saved.dashboards).toEqual([
      expect.objectContaining({ id: dashboard.id, name: "Operations" }),
    ]);

    const loaded = await runEffect(
      context.service.getSidebarPreference(request(headers), tenant.id),
    );

    expect(loaded).toEqual(saved);
  });

  it("drops an unknown dashboard token instead of rejecting the save", async () => {
    const context = makeContext();
    const tenant = await createTenant(context);
    const dashboard = await createDashboard(context, tenant.id);

    const saved = await runEffect(
      context.service.saveSidebarPreference(request(headers), tenant.id, {
        order: ["overview"],
        pinned: ["section:policies", `dashboard:${dashboard.id}`, "dashboard:deleted"],
      }),
    );

    expect(saved.preference.pinned).toEqual(["section:policies", `dashboard:${dashboard.id}`]);
    expect(saved.dashboards).toHaveLength(1);
  });

  it("drops a deleted dashboard from the returned rail", async () => {
    const context = makeContext();
    const tenant = await createTenant(context);
    const dashboard = await createDashboard(context, tenant.id);

    await runEffect(
      context.service.saveSidebarPreference(request(headers), tenant.id, {
        order: ["overview"],
        pinned: [`dashboard:${dashboard.id}`],
      }),
    );
    await runEffect(context.service.deleteDashboard(request(headers), tenant.id, dashboard.id));

    const loaded = await runEffect(
      context.service.getSidebarPreference(request(headers), tenant.id),
    );

    expect(loaded.preference.pinned).toEqual([]);
    expect(loaded.dashboards).toEqual([]);
  });

  it("rejects order entries that are not real sections", async () => {
    const context = makeContext();
    const tenant = await createTenant(context);

    await expect(
      runEffect(
        context.service.saveSidebarPreference(request(headers), tenant.id, {
          order: ["section:overview"],
          pinned: [],
        }),
      ),
    ).rejects.toThrow(/known section/);
  });
});
