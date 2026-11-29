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
  for (let tick = 0; tick < 3; tick++) {
    for (let index = 0; index < 10; index++) await Promise.resolve();
    await vi.advanceTimersByTimeAsync(1);
  }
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

  it("retries a failed probe after backoff", async () => {
    let attempts = 0;
    const fetcher = recorder<[RequestInfo | URL, RequestInit?], Promise<Response>>(async () => {
      attempts += 1;

      if (attempts === 1) throw new Error("offline");

      return new Response(JSON.stringify({ build: "build-b" }), {
        headers: { [DEPLOYMENT_HEADER]: "build-b" },
      });
    });
    restoreFetch = installGlobals({ fetch: fetcher });

    installSkewProtection();
    checkDeploymentOnNavigation();
    await flushAsync();

    expect(fetcher.calls).toHaveLength(1);
    expect(pendingDeployment()).toBeNull();

    await vi.advanceTimersByTimeAsync(500);
    await flushAsync();

    expect(fetcher.calls).toHaveLength(2);
    expect(pendingDeployment()).toBe("build-b");
  });

  it("times out a hung probe instead of leaving it in flight", async () => {
    let attempts = 0;
    const fetcher = recorder<[RequestInfo | URL, RequestInit?], Promise<Response>>(
      (_input, init) => {
        attempts += 1;

        return new Promise((_resolve, reject) => {
          init?.signal?.addEventListener("abort", () =>
            reject(new DOMException("Aborted", "AbortError")),
          );
        });
      },
    );
    restoreFetch = installGlobals({ fetch: fetcher });

    installSkewProtection();
    checkDeploymentOnNavigation();
    await flushAsync();

    expect(fetcher.calls).toHaveLength(1);

    await vi.advanceTimersByTimeAsync(10_000);
    await vi.advanceTimersByTimeAsync(500);
    await flushAsync();

    expect(fetcher.calls.length).toBeGreaterThanOrEqual(2);
    expect(pendingDeployment()).toBeNull();
  });

  it("stops probing when the host tears the poller down", async () => {
    let attempts = 0;
    const fetcher = recorder<[RequestInfo | URL, RequestInit?], Promise<Response>>(
      (_input, init) => {
        attempts += 1;

        return new Promise((_resolve, reject) => {
          init?.signal?.addEventListener("abort", () =>
            reject(new DOMException("Aborted", "AbortError")),
          );
        });
      },
    );
    restoreFetch = installGlobals({ fetch: fetcher });

    installSkewProtection();
    checkDeploymentOnNavigation();
    await flushAsync();

    expect(fetcher.calls).toHaveLength(1);

    resetSkewProtectionForTests();
    await vi.advanceTimersByTimeAsync(60_000);
    await flushAsync();

    expect(fetcher.calls).toHaveLength(1);
    expect(pendingDeployment()).toBeNull();
  });

  it("drops a probe that arrives while another is in flight", async () => {
    let release!: () => void;
    const fetcher = recorder<[RequestInfo | URL, RequestInit?], Promise<Response>>(
      () =>
        new Promise((resolve) => {
          release = () =>
            resolve(
              new Response(JSON.stringify({ build: "build-b" }), {
                headers: { [DEPLOYMENT_HEADER]: "build-b" },
              }),
            );
        }),
    );
    restoreFetch = installGlobals({ fetch: fetcher });

    installSkewProtection();
    checkDeploymentOnNavigation();
    await flushAsync();

    expect(fetcher.calls).toHaveLength(1);

    // The navigation floor is satisfied, but the first request is still open:
    // the semaphore must drop the second probe rather than start it.
    await vi.advanceTimersByTimeAsync(1_000);
    checkDeploymentOnNavigation();
    await flushAsync();

    expect(fetcher.calls).toHaveLength(1);

    release();
    await flushAsync();

    expect(fetcher.calls).toHaveLength(1);
    expect(pendingDeployment()).toBe("build-b");
  });
});
