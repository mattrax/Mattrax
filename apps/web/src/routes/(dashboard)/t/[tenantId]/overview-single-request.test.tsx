// @vitest-environment happy-dom
import { AccountId, DashboardId, TenantId, WidgetId } from "@mattrax/crypto";
import { createRouter, memoryHistory } from "@solidjs/router";
import { render } from "@solidjs/web";
import type { JSX } from "@solidjs/web";
import { QueryClient, QueryClientProvider } from "@tanstack/solid-query";
import type { MeResponse } from "@mattrax/enterprise-domain/client";
import { flush } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ME_QUERY_KEY } from "~/lib/me-keys";
import TenantOverviewPage from "./index";

const TENANT = "tenant-1";
const originalFetch = globalThis.fetch;
const requests: string[] = [];

const me = (): MeResponse => ({
  account: {
    id: AccountId.fromParam("account-1"),
    name: "Ada Lovelace",
    email: "ada@example.com",
    emailVerified: true,
    mfaEnabled: false,
    totpEnabled: false,
    passkeyEnabled: true,
    mfaRequired: false,
    defaultTenantId: TenantId.fromParam(TENANT),
  },
  tenants: [
    {
      id: TenantId.fromParam(TENANT),
      name: "Acme",
      slug: "acme",
      role: "owner",
      roleName: "Owner",
      roleKind: "built-in",
      permissions: ["dashboards.read", "dashboards.write", "devices.read"],
    },
  ],
});

const overview = () => ({
  health: {
    counts: { total: 1, healthy: 1, attention: 0, critical: 0, missing: 0, stale: 0, unknown: 0 },
    reasons: [],
    devices: [],
    software: {
      feed: {
        source: "sofa",
        url: "https://sofafeed.example/macos.json",
        available: true,
        stale: false,
        fetchedAt: "2026-11-30T00:00:00.000Z",
        error: null,
        latestVersion: "15.1",
        minimumSupportedVersion: "13.0",
      },
      counts: {
        total: 0,
        upToDate: 0,
        updateAvailable: 0,
        securityRequired: 0,
        behind: 0,
        unknown: 0,
        notApplicable: 0,
      },
      devices: [],
    },
  },
  dashboard: {
    id: DashboardId.fromParam("dashboard-1"),
    name: "Ops overview",
    description: null,
    isDefault: true,
    widgetCount: 1,
    previewWidgets: [],
    widgets: [
      {
        id: WidgetId.fromParam("wg_widget1"),
        type: "stat",
        title: "Managed devices",
        config: { dataset: "devices", query: { all: [] }, label: "devices" },
        x: 0,
        y: 0,
        w: 3,
        h: 2,
        createdAt: "2026-01-01T00:00:00.000Z",
        updatedAt: "2026-01-01T00:00:00.000Z",
      },
    ],
    createdAt: "2026-01-01T00:00:00.000Z",
    updatedAt: "2026-01-01T00:00:00.000Z",
  },
  widgets: { results: [{ total: 42, rows: [], buckets: [] }] },
});

const mockFetch = () => {
  globalThis.fetch = ((input: RequestInfo | URL) => {
    const url = typeof input === "string" ? input : input instanceof URL ? input.href : input.url;

    requests.push(url);

    if (url.includes("/overview"))
      return Promise.resolve(
        new Response(JSON.stringify(overview()), {
          status: 200,
          headers: { "content-type": "application/json" },
        }),
      );

    // Onboarding and OS compliance are independent reads; keep them pending so
    // the assertion only observes the overview surface.
    return new Promise<Response>(() => {});
  }) as typeof fetch;
};

const cleanups: Array<() => void> = [];

const mount = () => {
  const queryClient = new QueryClient({
    defaultOptions: {
      queries: { retry: false, gcTime: Number.POSITIVE_INFINITY, staleTime: 30_000 },
    },
  });

  queryClient.setQueryData(ME_QUERY_KEY, me());

  const Router = createRouter({
    routes: [{ path: "/t/:tenantId", component: () => <TenantOverviewPage /> }],
    history: memoryHistory("/t/" + TENANT),
  });
  const host = document.createElement("div");

  document.body.append(host);
  cleanups.push(
    render(
      () => (
        <QueryClientProvider client={queryClient}>
          <Router>{(props: { children?: JSX.Element }) => props.children}</Router>
        </QueryClientProvider>
      ),
      host,
    ),
    () => queryClient.clear(),
  );
  flush();

  return host;
};

beforeEach(() => {
  requests.length = 0;
  mockFetch();
});

afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();

  document.body.replaceChildren();
  globalThis.fetch = originalFetch;
});

describe("overview single request", () => {
  it("renders the dashboard and widget results from the overview response without a widget batch", async () => {
    const host = mount();

    await vi.waitFor(
      () => {
        flush();
        expect(host.textContent).toContain("Ops overview");
      },
      { interval: 1 },
    );

    await vi.waitFor(
      () => {
        flush();
        expect(host.textContent).toContain("42");
      },
      { interval: 1 },
    );

    expect(requests.filter((url) => url.includes("/overview"))).toHaveLength(1);
    expect(requests.some((url) => url.includes("/dashboard-query/batch"))).toBe(false);
    expect(requests.some((url) => url.includes("/dashboards"))).toBe(false);
    expect(requests.some((url) => url.includes("/device-health"))).toBe(false);
  });
});
