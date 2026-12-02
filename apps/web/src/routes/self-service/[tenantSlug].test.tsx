// @vitest-environment happy-dom
import { QueryClient, QueryClientProvider } from "@tanstack/solid-query";
import { render } from "@solidjs/web";
import { flush } from "solid-js";
import { afterEach, describe, expect, it } from "vitest";
import { SelfServiceEntryPage } from "./[tenantSlug]";

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const dispose of cleanups.splice(0)) dispose();
  document.body.replaceChildren();
});

describe("self-service entry route render", () => {
  it("mounts without reading the approval signal before it is declared", () => {
    const host = document.createElement("div");
    const client = new QueryClient({
      defaultOptions: { queries: { retry: false, staleTime: Infinity } },
    });

    document.body.append(host);

    // The crash this guards against happens during owner creation, before any
    // query resolves, so rendering the route structure is enough to catch it.
    expect(() => {
      cleanups.push(
        render(
          () => (
            <QueryClientProvider client={client}>
              <SelfServiceEntryPage
                tenantSlug=""
                session={() => ({ data: { user: { id: "account-1" } }, isPending: false })}
              />
            </QueryClientProvider>
          ),
          host,
        ),
      );
      flush();
    }).not.toThrow();

    // The route may defer its body behind the async boundary; reaching this
    // point without a ReferenceError is the regression check.
    expect(host).toBeInstanceOf(HTMLDivElement);
  });
});
