// @vitest-environment happy-dom
import { createRouter, memoryHistory } from "@solidjs/router";
import { render } from "@solidjs/web";
import type { JSX } from "@solidjs/web";
import { QueryClient, QueryClientProvider } from "@tanstack/solid-query";
import { flush } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { clearBrowserTenantDirectory, rememberTenants } from "~/lib/tenant";
import AboutSettingsPage from "./about";

const originalFetch = globalThis.fetch;

const slug = "acme";
const id = "tenant-a1b2";

const updateBody = {
  current: "1.4.0",
  latest: "1.5.0",
  updateAvailable: true,
  checkedAt: "2026-11-30T00:00:00.000Z",
  stale: false,
  notesUrl: "https://github.com/mattrax/Mattrax/releases/tag/v1.5.0",
  releasedAt: "2026-11-30T00:00:00Z",
  image: "ghcr.io/mattrax/mattrax:1.5.0",
};

const cleanups: Array<() => void> = [];

const mountSlugPage = () => {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false, gcTime: Number.POSITIVE_INFINITY } },
  });
  const Router = createRouter({
    routes: [
      {
        path: "/t/:tenantId/settings/about",
        component: () => <AboutSettingsPage />,
      },
    ],
    history: memoryHistory(`/t/${slug}/settings/about`),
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
  rememberTenants([{ id, slug, name: "Acme" }], "account-1", {
    isServer: false,
    getRequestEvent: () => undefined,
  });
  globalThis.fetch = (async (input: RequestInfo | URL) => {
    const url =
      typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;

    if (url.startsWith("/api/deployment/update")) return Response.json(updateBody);
    if (url.startsWith("/api/version")) return Response.json({ version: "1.4.0" });

    return Response.json({});
  }) as typeof fetch;
});

afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  clearBrowserTenantDirectory();
  document.body.replaceChildren();
  globalThis.fetch = originalFetch;
});

describe("About page tenant addressing", () => {
  it("sends the resolved organisation id for a slug-addressed page", async () => {
    const urls: string[] = [];
    const previous = globalThis.fetch;
    globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
      const url =
        typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      urls.push(url);

      return previous(input, init);
    }) as typeof fetch;

    try {
      mountSlugPage();

      await vi.waitFor(() => {
        flush();
        expect(urls).toContain(`/api/deployment/update?tenantId=${id}`);
      });

      expect(urls.some((url) => url.includes(`tenantId=${slug}`))).toBe(false);
    } finally {
      globalThis.fetch = previous;
    }
  });
});
