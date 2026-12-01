// @vitest-environment node

import { renderToString } from "@solidjs/web";
import { provideRequestEvent } from "@solidjs/web/storage";
import { RouterContext } from "@solidjs/router";
import { QueryClient, QueryClientProvider } from "@tanstack/solid-query";
import { createSignal, getOwner } from "solid-js";
import { describe, expect, it } from "vitest";
import { AppShell } from "./app-shell";

const location = {
  pathname: "/t/acme",
  search: "",
  hash: "",
  query: {},
  state: null,
  key: "ssr",
};

const router = {
  base: { params: { tenantId: "acme" }, resolvePath: (path: string) => path },
  location,
  matches: () => [],
  _source: createSignal(0)[0],
  _owner: getOwner(),
};

describe("AppShell SSR", () => {
  it("renders the loading frame instead of page children on the server", () => {
    const event = {
      request: new Request("https://dashboard.test/t/acme"),
      locals: {},
      response: { headers: new Headers() },
    };
    const html = provideRequestEvent(event, () =>
      renderToString(() => (
        <QueryClientProvider client={new QueryClient()}>
          <RouterContext value={router as never}>
            <AppShell user={undefined} onSignOut={() => {}}>
              <p>server page content</p>
            </AppShell>
          </RouterContext>
        </QueryClientProvider>
      )),
    );

    expect(html).toContain("Loading page…");
    expect(html).not.toContain("server page content");
  });
});
