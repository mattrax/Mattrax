// @vitest-environment happy-dom
import { AccountId, TenantId } from "@mattrax/crypto";
import { createRouter, memoryHistory } from "@solidjs/router";
import { render } from "@solidjs/web";
import type { JSX } from "@solidjs/web";
import { QueryClient, QueryClientProvider } from "@tanstack/solid-query";
import { DashboardReport as DashboardReportSchema } from "@mattrax/enterprise-domain/client";
import type { MeResponse } from "@mattrax/enterprise-domain/client";
import { Schema } from "effect";
import { flush } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { enterpriseKeys } from "~/lib/enterprise/keys";
import type { DashboardReport } from "@mattrax/enterprise-domain/client";
import { ME_QUERY_KEY } from "~/lib/me-keys";
import DashboardReportsPanel from "./reports";

const TENANT = "tenant-1";
const DASHBOARD = "dash-1";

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
      permissions: ["dashboards.read", "dashboards.write"],
    },
  ],
});

const report = (id: string, name: string): DashboardReport =>
  Schema.decodeUnknownSync(DashboardReportSchema)({
    id: `rp_${id}`,
    dashboardId: "db_dashboard",
    name,
    frequency: "weekly",
    hourUtc: 8,
    format: "csv",
    enabled: true,
    recipients: { memberAccountIds: [], emails: ["ops@example.com"] },
    lastPeriod: null,
    lastRunAt: null,
    nextRunAt: null,
    createdAt: "2026-01-01T00:00:00.000Z",
    updatedAt: "2026-01-01T00:00:00.000Z",
  });

const originalFetch = globalThis.fetch;
let resolveSend!: (response: Response) => void;
let sendStarted!: () => void;
let sendGate: Promise<Response>;
let sendRequested: Promise<void>;
let fetchUrls: string[];

const requestUrl = (input: RequestInfo | URL): string => {
  if (typeof input === "string") return input;
  if (input instanceof URL) return input.href;

  return input.url;
};

const deferredSend = () => {
  sendGate = new Promise<Response>((resolve) => {
    resolveSend = resolve;
  });
  sendRequested = new Promise<void>((resolve) => {
    sendStarted = resolve;
  });

  globalThis.fetch = ((input: RequestInfo | URL) => {
    const url = requestUrl(input);

    fetchUrls.push(url);

    if (url.endsWith("/send")) {
      sendStarted();

      return sendGate;
    }

    return Promise.resolve(new Response(null, { status: 503 }));
  }) as typeof fetch;
};

const client = (reports: ReadonlyArray<DashboardReport>) => {
  const value = new QueryClient({
    defaultOptions: { queries: { retry: false, gcTime: Number.POSITIVE_INFINITY } },
  });

  value.setQueryData(ME_QUERY_KEY, me());
  value.setQueryData(enterpriseKeys.dashboardReports(TENANT, DASHBOARD), { reports });
  value.setQueryData(enterpriseKeys.accounts(TENANT), { accounts: [] });

  return value;
};

const cleanups: Array<() => void> = [];

const mount = (queryClient: QueryClient) => {
  const Router = createRouter({
    routes: [
      {
        path: "/t/:tenantId/dashboards/:dashboardId",
        component: () => <DashboardReportsPanel tenantId={TENANT} dashboardId={DASHBOARD} />,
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

const buttons = (host: HTMLElement, label: string) =>
  [...host.querySelectorAll("button")].filter(
    (candidate) => candidate.textContent?.trim() === label,
  );

beforeEach(() => {
  fetchUrls = [];
  deferredSend();
});

afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();

  document.body.replaceChildren();
  globalThis.fetch = originalFetch;
});

describe("scheduled report send state", () => {
  it("only marks the report that was triggered as sending", async () => {
    const host = mount(
      client([report("weekly", "Weekly digest"), report("monthly", "Monthly digest")]),
    );

    await vi.waitFor(() => expect(buttons(host, "Send now")).toHaveLength(2), { interval: 1 });

    buttons(host, "Send now")[0]!.click();
    await sendRequested;
    await vi.waitFor(
      () => {
        flush();
        expect(buttons(host, "Sending…")).toHaveLength(1);
      },
      { interval: 1 },
    );

    expect(buttons(host, "Sending…")[0]!.disabled).toBe(true);
    expect(buttons(host, "Send now")).toHaveLength(1);
    expect(buttons(host, "Send now")[0]!.disabled).toBe(false);
    expect(fetchUrls.filter((url) => url.endsWith("/send"))).toHaveLength(1);

    resolveSend(new Response(null, { status: 503 }));

    await vi.waitFor(
      () => {
        flush();
        expect(buttons(host, "Send now")).toHaveLength(2);
      },
      { interval: 1 },
    );
    expect(buttons(host, "Sending…")).toHaveLength(0);
  });
});
