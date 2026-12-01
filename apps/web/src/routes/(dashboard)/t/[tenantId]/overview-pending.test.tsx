// @vitest-environment happy-dom
import { createRouter, memoryHistory } from "@solidjs/router";
import { render } from "@solidjs/web";
import type { JSX } from "@solidjs/web";
import { QueryClient, QueryClientProvider } from "@tanstack/solid-query";
import { flush, Loading } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import TenantOverviewPage from "./index";

const originalFetch = globalThis.fetch;

/** Hold every request open so the single overview query stays pending. */
const holdRequests = () => {
  globalThis.fetch = (() => new Promise<Response>(() => {})) as typeof fetch;
};

const cleanups: Array<() => void> = [];

const mount = () => {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false, gcTime: Number.POSITIVE_INFINITY } },
  });
  const Router = createRouter({
    routes: [{ path: "/t/:tenantId", component: () => <TenantOverviewPage /> }],
    history: memoryHistory("/t/tenant-1"),
  });
  const host = document.createElement("div");

  document.body.append(host);
  cleanups.push(
    render(
      () => (
        <QueryClientProvider client={queryClient}>
          <Router>
            {(props: { children?: JSX.Element }) => (
              <Loading fallback={<p>Loading route</p>}>{props.children}</Loading>
            )}
          </Router>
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

describe("overview while the overview query is pending", () => {
  it("shows a loading shell without previewing a dashboard or offering creation", async () => {
    const host = mount();

    await vi.waitFor(
      () => {
        flush();
        expect(host.textContent).toContain("Loading overview");
      },
      { interval: 1 },
    );
    expect(host.querySelector('[role="status"]')?.textContent).toContain("Loading overview");
    expect(host.textContent).not.toContain("Create from this layout");
    expect(host.textContent).not.toContain("Customise overview");
    expect(host.textContent).not.toContain("Built-in preview");
  });
});
