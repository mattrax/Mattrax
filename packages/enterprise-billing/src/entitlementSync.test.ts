import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import { entitlementTargetProblem, makeEntitlementSync } from "./entitlementSync.ts";

const entitlement = {
  organizationId: "org-1",
  plan: "device",
  status: "canceled",
  revision: 7,
} as const;

describe("entitlement sync", () => {
  it("reports the destination problem so composition roots can fail fast", () => {
    expect(entitlementTargetProblem("https://app.example.com")).toBeNull();
    expect(entitlementTargetProblem("ftp://app.example.com")).toBe(
      "CLOUD_URL must be an http(s) URL",
    );
    expect(entitlementTargetProblem("http://app.example.com")).toContain("must be an https URL");
    expect(entitlementTargetProblem("http://localhost:8787")).toContain("must be an https URL");
    expect(
      entitlementTargetProblem("http://localhost:8787", { allowInsecureHttp: "development-only" }),
    ).toBeNull();
    expect(
      entitlementTargetProblem("http://app.example.com", { allowInsecureHttp: "development-only" }),
    ).toContain("must be an https URL");
  });

  it("sends the billing revision with the authenticated entitlement snapshot", async () => {
    let request: Request | undefined;
    const sync = makeEntitlementSync({
      url: "https://app.example.com",
      token: "services-token",
      fetch: async (input, init) => {
        request = new Request(input, init);
        return new Response(null, { status: 204 });
      },
    });

    await Effect.runPromise(sync(entitlement));

    expect(request?.url).toBe("https://app.example.com/api/internal/billing/entitlement");
    expect(request?.headers.get("authorization")).toBe("Bearer services-token");
    await expect(request?.json()).resolves.toEqual(entitlement);
  });

  it("reports a misconfigured target as a typed failure", async () => {
    const sync = makeEntitlementSync({
      url: "ftp://app.example.com",
      token: "services-token",
      fetch: async () => new Response(null, { status: 204 }),
    });

    const error = await Effect.runPromise(sync(entitlement).pipe(Effect.flip));

    expect(error).toMatchObject({
      _tag: "EntitlementSyncMisconfigured",
      message: "CLOUD_URL must be an http(s) URL",
    });
  });

  it("refuses to send the shared token to a non-loopback HTTP origin", async () => {
    let requested = false;
    const sync = makeEntitlementSync({
      url: "http://cloud.example.com",
      token: "services-token",
      fetch: async () => {
        requested = true;

        return new Response(null, { status: 204 });
      },
    });

    const error = await Effect.runPromise(sync(entitlement).pipe(Effect.flip));

    expect(error).toMatchObject({ _tag: "EntitlementSyncMisconfigured" });
    expect(requested).toBe(false);
  });

  it("refuses loopback HTTP unless development mode is explicit", async () => {
    let requested = false;
    const sync = makeEntitlementSync({
      url: "http://127.0.0.1:8787",
      token: "services-token",
      fetch: async () => {
        requested = true;

        return new Response(null, { status: 204 });
      },
    });

    const error = await Effect.runPromise(sync(entitlement).pipe(Effect.flip));

    expect(error).toMatchObject({
      _tag: "EntitlementSyncMisconfigured",
      message:
        "CLOUD_URL must be an https URL; plaintext HTTP is only allowed for an explicit loopback development origin.",
    });
    expect(requested).toBe(false);
  });

  it("allows loopback HTTP only in the explicit development mode", async () => {
    let request: Request | undefined;
    const sync = makeEntitlementSync({
      url: "http://localhost:8787",
      token: "services-token",
      allowInsecureHttp: "development-only",
      fetch: async (input, init) => {
        request = new Request(input, init);

        return new Response(null, { status: 204 });
      },
    });

    await Effect.runPromise(sync(entitlement));

    expect(request?.url).toBe("http://localhost:8787/api/internal/billing/entitlement");
    expect(request?.headers.get("authorization")).toBe("Bearer services-token");
  });

  it("keeps development mode loopback-only", async () => {
    let requested = false;
    const sync = makeEntitlementSync({
      url: "http://cloud.example.com",
      token: "services-token",
      allowInsecureHttp: "development-only",
      fetch: async () => {
        requested = true;

        return new Response(null, { status: 204 });
      },
    });

    const error = await Effect.runPromise(sync(entitlement).pipe(Effect.flip));

    expect(error).toMatchObject({ _tag: "EntitlementSyncMisconfigured" });
    expect(requested).toBe(false);
  });

  it("distinguishes a missing HTTP client from a network failure", async () => {
    const sync = makeEntitlementSync({ url: "https://app.example.com", token: "services-token" });
    const error = await Effect.runPromise(sync(entitlement).pipe(Effect.flip));

    expect(error).toMatchObject({ _tag: "EntitlementSyncMisconfigured" });
  });

  it("rejects a revision the receiver would refuse before the round trip", async () => {
    let requested = false;
    const sync = makeEntitlementSync({
      url: "https://app.example.com",
      token: "services-token",
      fetch: async () => {
        requested = true;

        return new Response(null, { status: 204 });
      },
    });

    const error = await Effect.runPromise(
      sync({ organizationId: "org-1", plan: "free", status: null, revision: 0 }).pipe(Effect.flip),
    );

    expect(error).toMatchObject({
      _tag: "EntitlementSyncInvalid",
      message: "The billing entitlement is not valid.",
    });
    expect(requested).toBe(false);
  });

  it("reports a transport failure as unavailable", async () => {
    const sync = makeEntitlementSync({
      url: "https://app.example.com",
      token: "services-token",
      fetch: async () => {
        throw new Error("network down");
      },
    });

    const error = await Effect.runPromise(sync(entitlement).pipe(Effect.flip));

    expect(error).toMatchObject({
      _tag: "EntitlementSyncUnavailable",
      message: "The application deployment is unavailable.",
    });
  });

  it("surfaces a receiver rejection with its status so Stripe can retry", async () => {
    const sync = makeEntitlementSync({
      url: "https://app.example.com",
      token: "services-token",
      fetch: async () => new Response("rejected", { status: 400 }),
    });

    const error = await Effect.runPromise(sync(entitlement).pipe(Effect.flip));

    expect(error).toMatchObject({
      _tag: "EntitlementSyncRejected",
      message: "rejected",
      status: 400,
    });
  });
});
