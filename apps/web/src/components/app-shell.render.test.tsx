// @vitest-environment happy-dom

import { createRouter, memoryHistory } from "@solidjs/router";
import { render } from "@solidjs/web";
import type { JSX } from "@solidjs/web";
import { QueryClient, QueryClientProvider } from "@tanstack/solid-query";
import { flush } from "solid-js";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { ME_QUERY_KEY } from "~/lib/me-keys";
import { AppShell } from "./app-shell";

const cleanups: Array<() => void> = [];
const originalFetch = globalThis.fetch;

const me = {
  account: {
    id: "account-1",
    name: "Test Account",
    email: "test@example.com",
    emailVerified: true,
    mfaEnabled: false,
    totpEnabled: false,
    passkeyEnabled: false,
    mfaRequired: false,
    defaultTenantId: null,
  },
  tenants: [],
};

const mountShell = () => {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false, staleTime: Infinity } },
  });
  queryClient.setQueryData(ME_QUERY_KEY, me);

  const Router = createRouter({
    routes: [{ path: "/dashboard", component: () => null }],
    history: memoryHistory("/dashboard"),
  });
  const host = document.createElement("div");

  document.body.append(host);
  cleanups.push(
    render(
      () => (
        <QueryClientProvider client={queryClient}>
          <Router>
            {(props: { children?: JSX.Element }) => (
              <AppShell user={me.account} onSignOut={() => undefined}>
                {props.children}
              </AppShell>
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

beforeEach(() => {
  // A signed-out preload stops the session store reaching the network; the
  // shell test only cares about mounting the chrome and its effects.
  (globalThis as { __MATTRAX_SESSION__?: unknown }).__MATTRAX_SESSION__ = null;
  globalThis.fetch = async () => new Response(null, { status: 401 });
});

afterEach(() => {
  for (const dispose of cleanups.splice(0).reverse()) dispose();
  document.body.replaceChildren();
  globalThis.fetch = originalFetch;
  delete (globalThis as { __MATTRAX_SESSION__?: unknown }).__MATTRAX_SESSION__;
});

describe("AppShell", () => {
  it("mounts and disposes without registering cleanup in a forbidden scope", () => {
    const host = mountShell();

    expect(host.querySelector('[data-slot="app-shell"]')).not.toBeNull();
  });

  it("renders the reference links in the sidebar footer", () => {
    const host = mountShell();
    const resources = host.querySelector('nav[aria-label="Resources"]');

    expect(resources).not.toBeNull();
    expect(
      [...resources!.querySelectorAll("a")].map((link) => ({
        label: link.textContent,
        href: link.getAttribute("href"),
        target: link.getAttribute("target"),
      })),
    ).toEqual([
      { label: "Docs", href: "/docs/", target: "_self" },
      {
        label: "Feedback",
        href: "mailto:hello@mattrax.app?subject=Mattrax%20feedback",
        target: null,
      },
      {
        label: "Star on GitHub",
        href: "https://github.com/mattrax/Mattrax",
        target: "_blank",
      },
      {
        label: "Get support",
        href: "mailto:hello@mattrax.app?subject=Mattrax%20support",
        target: null,
      },
    ]);
  });
});
