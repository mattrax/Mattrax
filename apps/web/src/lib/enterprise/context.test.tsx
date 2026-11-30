// @vitest-environment happy-dom
import { createComponent, flush } from "solid-js";
import { render } from "@solidjs/web";
import { describe, expect, it } from "vitest";
import { recorder } from "../../../../../packages/config/testing/recorder.ts";
import {
  createEnterpriseServices,
  EnterpriseProvider,
  useEnterprise,
  useEnterpriseClient,
} from "./context";

describe("enterprise client injection boundary", () => {
  it("substitutes one domain client without fabricating the facade", async () => {
    const queryDashboard = recorder(async (_tenantId: string, _request: unknown) => ({
      total: 1,
      rows: [],
      buckets: [],
    }));
    const services = createEnterpriseServices({ dashboards: { queryDashboard: queryDashboard as never } });

    await services.api.queryDashboard("tenant-1", { dataset: "devices", query: { all: [] } });

    expect(queryDashboard.calls).toHaveLength(1);
    expect(queryDashboard.calls[0]?.[0]).toBe("tenant-1");

    // Every other domain is still the live client rather than a stub.
    expect(services.clients.dashboards.queryDashboard).toBe(queryDashboard);
    expect(typeof services.api.listDashboards).toBe("function");
    expect(typeof services.clients.devices.getDeviceHealth).toBe("function");
  });

  it("derives query helpers from the substituted clients", async () => {
    const getDashboard = recorder(async () => ({ id: "dashboard-override" }));
    const services = createEnterpriseServices({ dashboards: { getDashboard: getDashboard as never } });
    const options = services.queries.dashboard("tenant-1", "dashboard-1");

    const queryFn = options.queryFn as (context: never) => Promise<{ id: string }>;

    await queryFn({} as never);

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
