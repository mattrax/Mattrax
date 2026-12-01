import { Effect, Layer } from "effect";
import { HttpClient, HttpClientResponse } from "effect/http";
import * as enterpriseDomainClient from "@mattrax/enterprise-domain/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { installGlobal } from "../../../../packages/config/testing/globals.ts";
import { deviceExportPath, enterprise } from "./enterprise";
import { ApprovalRequiredError, approvalRetryFor, clearApprovalRetry } from "./approval-retry";
import type { EnterpriseRequestContext } from "./enterprise";
import { createTenantDirectory } from "./tenant";

type CapturedRequest = {
  readonly method: string;
  readonly url: string;
  readonly headers: Record<string, string | string[] | undefined>;
};

const transportState = {
  requests: [] as Array<CapturedRequest>,
  responses: [] as Array<unknown>,
};

/** A recording HttpClient layer: the transport is injected per call, not mocked globally. */
const recordingTransport = Layer.succeed(
  HttpClient.HttpClient,
  HttpClient.make((request) =>
    Effect.sync(() => {
      transportState.requests.push({
        method: request.method,
        url: request.url,
        headers: { ...request.headers },
      });

      const response = transportState.responses.shift() ?? { status: "ok" };

      return HttpClientResponse.fromWeb(
        request,
        response instanceof Response ? response : Response.json(response),
      );
    }),
  ),
);

const context: EnterpriseRequestContext = { transport: recordingTransport };

const installResponses = (...responses: Array<unknown>) => {
  transportState.responses.push(...responses);
};

const ssrContext = (): EnterpriseRequestContext => ({
  transport: recordingTransport,
  event: {
    request: new Request("https://dashboard.test/settings", {
      headers: { cookie: "__Host-mattrax_session=ssr-session" },
    }),
  },
});

const pathnameOf = (request: CapturedRequest) =>
  new URL(request.url, "https://dashboard.test").pathname;

let restoreLocation: () => void;

beforeEach(() => {
  restoreLocation = installGlobal("location", new URL("https://dashboard.test/settings"));
  transportState.requests.length = 0;
  transportState.responses.length = 0;
});

afterEach(() => {
  restoreLocation();
});

describe("enterprise client request security headers", () => {
  it("adds CSRF headers to generated typed mutations", async () => {
    installResponses({ status: "ok" }, { status: "ok", deletedTenants: [] });

    await enterprise.updateMe({ name: "New name" }, context);
    await enterprise.deleteAccount({ confirmEmail: "owner@example.com" }, context);

    expect(transportState.requests).toHaveLength(2);
    expect(transportState.requests[0]?.method).toBe("PATCH");
    expect(pathnameOf(transportState.requests[0]!)).toBe("/api/v1/me");
    expect(transportState.requests[0]?.headers["x-effect-auth-csrf"]).toBe("1");
    expect(transportState.requests[1]?.method).toBe("DELETE");
    expect(pathnameOf(transportState.requests[1]!)).toBe("/api/v1/me");
    expect(transportState.requests[1]?.headers["x-effect-auth-csrf"]).toBe("1");
  });

  it("does not add CSRF headers to safe generated requests", async () => {
    installResponses({ tenants: [] });

    await enterprise.listTenants(context);

    expect(transportState.requests[0]?.method).toBe("GET");
    expect(transportState.requests[0]?.headers["x-effect-auth-csrf"]).toBeUndefined();
    expect(transportState.requests[0]?.headers.origin).toBeUndefined();
  });

  it("forwards cookie and explicit Origin for SSR typed mutations", async () => {
    installResponses({ status: "ok" });

    await enterprise.updateMe({ name: "SSR name" }, ssrContext());

    expect(transportState.requests[0]?.headers["x-effect-auth-csrf"]).toBe("1");
    expect(transportState.requests[0]?.headers.origin).toBe("https://dashboard.test");
    expect(transportState.requests[0]?.headers.cookie).toBe("__Host-mattrax_session=ssr-session");
  });

  it("constructs the typed client once across repeated calls on one transport", async () => {
    // This is the one assertion that proves the production cache never
    // rebuilds the typed client; client-cache.test.ts covers the cache seam.
    // oxlint-disable-next-line testing/no-vitest-mocking
    const spy = vi.spyOn(enterpriseDomainClient, "makeEnterpriseClient");

    // A fresh origin guarantees a cold cache entry even though the recording
    // transport is shared with other cases in this file.
    restoreLocation();
    restoreLocation = installGlobal("location", new URL("https://client-reuse.test"));
    installResponses({ tenants: [] }, { tenants: [] });

    await enterprise.listTenants(context);
    await enterprise.listTenants(context);

    expect(spy).toHaveBeenCalledTimes(1);
    spy.mockRestore();
  });

  it("keeps SSR request cookies isolated when the typed client is reused", async () => {
    installResponses({ status: "ok" }, { status: "ok" });

    // The expensive typed client is cached across calls; a request's cookie
    // must still come from its own fiber and never from the previous call.
    const requestContext = (cookie: string): EnterpriseRequestContext => ({
      transport: recordingTransport,
      event: {
        request: new Request("https://dashboard.test/settings", { headers: { cookie } }),
      },
    });

    await enterprise.updateMe({ name: "First" }, requestContext("__Host-mattrax_session=first"));
    await enterprise.updateMe({ name: "Second" }, requestContext("__Host-mattrax_session=second"));

    expect(transportState.requests[0]?.headers.cookie).toBe("__Host-mattrax_session=first");
    expect(transportState.requests[1]?.headers.cookie).toBe("__Host-mattrax_session=second");
  });

  it("preserves bearer and custom headers on unsafe downloads", async () => {
    installResponses({ ok: true });

    const response = await enterprise.request("https://dashboard.test/api/v1/custom-export", {
      ...context,
      method: "POST",
      headers: {
        authorization: "Bearer oauth-token",
        "x-custom": "preserved",
      },
      body: { format: "json" },
    });

    expect(await response.json()).toEqual({ ok: true });
    expect(transportState.requests[0]?.method).toBe("POST");
    expect(pathnameOf(transportState.requests[0]!)).toBe("/api/v1/custom-export");
    expect(transportState.requests[0]?.headers["x-effect-auth-csrf"]).toBe("1");
    expect(transportState.requests[0]?.headers.authorization).toBe("Bearer oauth-token");
    expect(transportState.requests[0]?.headers["x-custom"]).toBe("preserved");
  });

  it("adds SSR Origin without discarding bearer download headers", async () => {
    installResponses({ ok: true });

    await enterprise.request("https://dashboard.test/api/v1/custom-export", {
      ...ssrContext(),
      method: "DELETE",
      headers: { authorization: "Bearer oauth-token" },
    });

    expect(transportState.requests[0]?.headers["x-effect-auth-csrf"]).toBe("1");
    expect(transportState.requests[0]?.headers.origin).toBe("https://dashboard.test");
    expect(transportState.requests[0]?.headers.cookie).toBe("__Host-mattrax_session=ssr-session");
    expect(transportState.requests[0]?.headers.authorization).toBe("Bearer oauth-token");
  });

  it("resolves a tenant slug when building the device CSV export path", () => {
    const directory = createTenantDirectory([{ id: "tenant-a1b2", slug: "acme", name: "Acme" }]);

    expect(deviceExportPath("acme", { q: "mac", staleDays: 30, limit: 100 }, directory)).toBe(
      "/api/v1/tenants/tenant-a1b2/devices/export?q=mac&staleDays=30&limit=100",
    );
    expect(() => deviceExportPath(undefined)).toThrow("Missing tenantId");
  });

  it("downloads the device CSV through the resolved tenant path", async () => {
    installResponses({});

    await enterprise.exportDevicesDownload("tenant-a1b2", { q: "mac" }, context);

    const request = transportState.requests[0]!;
    const url = new URL(request.url, "https://dashboard.test");

    expect(request.method).toBe("GET");
    expect(pathnameOf(request)).toBe("/api/v1/tenants/tenant-a1b2/devices/export");
    expect(url.searchParams.get("q")).toBe("mac");
  });

  it("keeps safe downloads header-preserving without CSRF", async () => {
    installResponses({ ok: true });

    await enterprise.request("https://dashboard.test/api/v1/custom-export", {
      ...context,
      headers: { authorization: "Bearer oauth-token" },
    });

    expect(transportState.requests[0]?.method).toBe("GET");
    expect(transportState.requests[0]?.headers["x-effect-auth-csrf"]).toBeUndefined();
    expect(transportState.requests[0]?.headers.authorization).toBe("Bearer oauth-token");
  });
});

describe("enterprise guarded calls", () => {
  it("surfaces an approval refusal with the registered replay handle", async () => {
    installResponses(
      Response.json(
        {
          _tag: "ApprovalRequired",
          message: "Needs approval",
          requestId: "req_test",
          status: "pending",
        },
        { status: 403 },
      ),
    );

    try {
      await expect(
        enterprise.request("https://dashboard.test/api/v1/custom-export", {
          ...context,
          method: "POST",
          body: { format: "json" },
        }),
      ).rejects.toBeInstanceOf(ApprovalRequiredError);

      const retry = approvalRetryFor("req_test");

      expect(retry?.action).toBe("approval");
      expect(retry?.requestId).toBe("req_test");
    } finally {
      clearApprovalRetry("req_test");
    }
  });
});
