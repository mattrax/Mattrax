import { AccountId, TenantId } from "@mattrax/crypto";
// @vitest-environment happy-dom
import { createRouter, memoryHistory } from "@solidjs/router";
import { render } from "@solidjs/web";
import type { JSX } from "@solidjs/web";
import { QueryClient, QueryClientProvider } from "@tanstack/solid-query";
import type { MeResponse } from "@mattrax/enterprise-domain/client";
import { flush } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ME_QUERY_KEY } from "~/lib/me-keys";
import DashboardPage from "./index";

const TENANT = "tenant-1";
const DASHBOARD = "dash-1";

const originalFetch = globalThis.fetch;

/** Hold every request open so the dashboard detail query stays pending. */
const holdRequests = () => {
  globalThis.fetch = (() => new Promise<Response>(() => {})) as typeof fetch;
};

/** A writable membership, so the empty state's CTA would be offered if shown. */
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
    superadmin: false,
  },
  tenants: [
    {
      id: TenantId.fromParam(TENANT),
      name: "Acme",
      slug: "acme",
      role: "owner",
      roleName: "Owner",
      roleKind: "built-in",
      permissions: ["dashboards.read", "dashboards.write"],
    },
  ],
});

const cleanups: Array<() => void> = [];

const mount = () => {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false, gcTime: Number.POSITIVE_INFINITY } },
  });

  queryClient.setQueryData(ME_QUERY_KEY, me());

  const Router = createRouter({
    routes: [
      {
        path: "/t/:tenantId/dashboards/:dashboardId",
        component: () => <DashboardPage />,
      },
    ],
    history: memoryHistory(`/t/${TENANT}/dashboards/${DASHBOARD}`),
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

beforeEach(holdRequests);

afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();

  document.body.replaceChildren();
  globalThis.fetch = originalFetch;
});

describe("dashboard page while the detail query is pending", () => {
  it("does not show the empty-dashboard state or its add-widget CTA", async () => {
    const host = mount();

    await vi.waitFor(
      () => {
        flush();
        expect(host.textContent).toContain("Loading dashboard");
      },
      { interval: 1 },
    );

    expect(host.querySelector('[role="status"]')?.textContent).toContain("Loading dashboard");
    expect(host.textContent).not.toContain("This dashboard is empty");
    expect(host.textContent).not.toContain("Add the first widget");
    expect(host.textContent).not.toContain("Ask a dashboard administrator");
  });
});
