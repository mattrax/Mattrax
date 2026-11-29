// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { installGlobals } from "../../../../packages/config/testing/globals.ts";
import { recorder } from "../../../../packages/config/testing/recorder.ts";
import { DEPLOYMENT_HEADER } from "./deployment-meta";
import {
  checkDeploymentOnNavigation,
  installSkewProtection,
  pendingDeployment,
  resetSkewProtectionForTests,
} from "./skew-protection";

/**
 * Effect's default scheduler dispatches fiber resumptions on a zero-delay
 * timer, so fake timers need one explicit tick after the microtasks settle.
 */
const flushAsync = async () => {
  for (let index = 0; index < 10; index++) await Promise.resolve();
  await vi.advanceTimersByTimeAsync(0);
  for (let index = 0; index < 10; index++) await Promise.resolve();
};

let restoreFetch: (() => void) | undefined;

beforeEach(() => {
  vi.useFakeTimers();
  resetSkewProtectionForTests();
  sessionStorage.clear();
  document.head.innerHTML = '<meta name="mattrax-build" content="build-a">';
});

afterEach(() => {
  restoreFetch?.();
  restoreFetch = undefined;
  vi.useRealTimers();
  resetSkewProtectionForTests();
  document.head.innerHTML = "";
});

describe("navigation deployment probe", () => {
  it("notices a new server build and raises the existing reload notice", async () => {
    const fetcher = recorder<[RequestInfo | URL, RequestInit?], Promise<Response>>(
      async () =>
        new Response(JSON.stringify({ build: "build-b" }), {
          headers: { [DEPLOYMENT_HEADER]: "build-b" },
        }),
    );
    restoreFetch = installGlobals({ fetch: fetcher });

    installSkewProtection();
    checkDeploymentOnNavigation();
    await flushAsync();

    expect(fetcher.calls).toHaveLength(1);
    expect(pendingDeployment()).toBe("build-b");
  });

  it("applies the navigation floor to a second immediate probe", async () => {
    const fetcher = recorder<[RequestInfo | URL, RequestInit?], Promise<Response>>(
      async () =>
        new Response(JSON.stringify({ build: "build-b" }), {
          headers: { [DEPLOYMENT_HEADER]: "build-b" },
        }),
    );
    restoreFetch = installGlobals({ fetch: fetcher });

    installSkewProtection();
    checkDeploymentOnNavigation();
    await flushAsync();
    checkDeploymentOnNavigation();
    await flushAsync();

    expect(fetcher.calls).toHaveLength(1);
  });
});
