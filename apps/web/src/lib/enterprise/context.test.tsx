// @vitest-environment happy-dom
import { DashboardId } from "@mattrax/crypto";
import { createComponent, flush } from "solid-js";
import { render } from "@solidjs/web";
import { QueryClient } from "@tanstack/solid-query";
import { describe, expect, it } from "vitest";
import { asFake, recorder } from "../../../../../packages/config/testing/recorder.ts";
import type { Dashboard, DashboardQueryResponse } from "@mattrax/enterprise-domain/client";
import type { createDashboardsClient } from "./dashboards";
import {
  createEnterpriseServices,
  EnterpriseProvider,
  useEnterprise,
  useEnterpriseClient,
} from "./context";

describe("enterprise client injection boundary", () => {
  it("substitutes one domain client without fabricating the facade", async () => {
    const queryDashboard = recorder(
      async (_tenantId: string, _request: unknown): Promise<DashboardQueryResponse> => ({
        total: 1,
        rows: [],
        buckets: [],
      }),
    );
    const services = createEnterpriseServices({
      dashboards: {
        queryDashboard:
          asFake<ReturnType<typeof createDashboardsClient>["queryDashboard"]>(queryDashboard),
      },
    });

    await services.api.queryDashboard("tenant-1", { dataset: "devices", query: { all: [] } });

    expect(queryDashboard.calls).toHaveLength(1);
    expect(queryDashboard.calls[0]?.[0]).toBe("tenant-1");

    // Every other domain is still the live client rather than a stub.
    expect(services.clients.dashboards.queryDashboard).toBe(queryDashboard);
    expect(typeof services.api.listDashboards).toBe("function");
    expect(typeof services.clients.devices.getDeviceHealth).toBe("function");
  });

  it("keeps live methods when an override field is undefined", () => {
    const services = createEnterpriseServices({
      dashboards: { queryDashboard: undefined },
    });

    expect(typeof services.clients.dashboards.queryDashboard).toBe("function");
  });

  it("derives query helpers from the substituted clients", async () => {
    const getDashboard = recorder(async (): Promise<Dashboard> => ({
      id: DashboardId.fromParam("db_dashboard-override"),
      name: "Override",
      description: null,
      isDefault: false,
      widgetCount: 0,
      createdAt: "2026-01-01T00:00:00.000Z",
      updatedAt: "2026-01-01T00:00:00.000Z",
      widgets: [],
    }));
    const services = createEnterpriseServices({
      dashboards: {
        getDashboard:
          asFake<ReturnType<typeof createDashboardsClient>["getDashboard"]>(getDashboard),
      },
    });
    const options = services.queries.dashboard("tenant-1", "dashboard-1");
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });

    await client.fetchQuery(options);

    expect(getDashboard.calls).toEqual([["tenant-1", "dashboard-1"]]);
  });

  it("provides the selected domain through the Solid context", () => {
    const services = createEnterpriseServices({
      dashboards: {
        queryDashboard: async () => ({ total: 0, rows: [], buckets: [] }),
      },
    });
    let seenClient: unknown;
    let seenApi: unknown;
    const container = document.createElement("div");

    function Consumer() {
      seenClient = useEnterpriseClient("dashboards");
      seenApi = useEnterprise().api;

      return document.createElement("span");
    }

    const dispose = render(
      () =>
        createComponent(EnterpriseProvider, {
          value: services,
          get children() {
            return createComponent(Consumer, {});
          },
        }),
      container,
    );
    flush();

    expect(seenClient).toBe(services.clients.dashboards);
    expect(seenApi).toBe(services.api);

    dispose();
  });
});
