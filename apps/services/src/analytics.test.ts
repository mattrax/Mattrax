import { Exit } from "effect";
import { describe, expect, it } from "vitest";
import type { AnalyticsClient } from "@mattrax/cloud-services/analytics";
import {
  createRelayAnalytics,
  createRelayAnalyticsTeardown,
  hashDeploymentId,
} from "./analytics.ts";

type Captured = Parameters<AnalyticsClient["capture"]>[0];

const fakeClient = () => {
  const events: Captured[] = [];
  const exceptions: Array<{ cause: unknown }> = [];

  const client: AnalyticsClient = {
    capture: (message) => {
      events.push(message);
    },
    captureException: (cause) => {
      exceptions.push({ cause });
    },
    flush: async () => {},
  };

  return { client, events, exceptions };
};

const licenseId = "mtx_lic_0123456789abcdef";

describe("APNs relay analytics", () => {
  it("is a no-op without POSTHOG_KEY and never constructs a client", () => {
    const analytics = createRelayAnalytics({});

    expect(analytics.enabled).toBe(false);
    expect(() => analytics.push({ kind: "licensed", licenseId }, "ok")).not.toThrow();
  });

  it("identifies a deployment by its hashed licence id and nothing raw", () => {
    const { client, events } = fakeClient();
    const analytics = createRelayAnalytics({ client });
    const hash = hashDeploymentId(licenseId);

    expect(analytics.enabled).toBe(true);
    analytics.push({ kind: "licensed", licenseId }, "error");

    expect(events).toHaveLength(1);
    const [event] = events;

    if (!event) throw new Error("no event captured");

    expect(event.event).toBe("apns_relay_push");
    expect(event.distinctId).toBe(hash);
    expect(event.properties).toMatchObject({
      $lib: "mattrax-services",
      path: "/v1/apns/push",
      deployment_id: hash,
      deployment_kind: "licensed",
      outcome: "error",
    });
    // The licence id itself must never be an identity or a property value.
    expect(JSON.stringify(events)).not.toContain(licenseId);
  });

  it("uses a shared identity for shared-secret callers and omits the deployment id", () => {
    const { client, events } = fakeClient();
    const analytics = createRelayAnalytics({ client });

    analytics.push({ kind: "shared-secret" }, "ok");

    const [event] = events;
    expect(event?.distinctId).toBe("relay:shared-secret");
    expect(event?.properties).toMatchObject({ deployment_kind: "shared-secret", outcome: "ok" });
    expect(event?.properties?.deployment_id).toBeUndefined();
  });

  it("tracks the flush after the 204 so shutdown can await it", async () => {
    let release!: () => void;
    const flushed = new Promise<void>((resolve) => {
      release = resolve;
    });
    const client: AnalyticsClient = {
      capture: () => {},
      captureException: () => {},
      flush: () => flushed,
    };
    const analytics = createRelayAnalytics({ client });

    analytics.push({ kind: "shared-secret" }, "ok");
    let drained = false;
    const waiting = analytics.flush().then(() => {
      drained = true;
    });

    await Promise.resolve();
    expect(drained).toBe(false);

    release();
    await waiting;

    expect(drained).toBe(true);
  });

  it("reports a flush failure through warn instead of rejecting", async () => {
    const warnings: string[] = [];
    const client: AnalyticsClient = {
      capture: () => {},
      captureException: () => {},
      flush: () => Promise.reject(new Error("posthog offline")),
    };
    const analytics = createRelayAnalytics({
      client,
      warn: (message) => warnings.push(message),
    });

    analytics.push({ kind: "shared-secret" }, "ok");
    await analytics.flush();

    expect(warnings).toHaveLength(1);
    expect(warnings[0]).toContain("posthog offline");
  });

  it("drains an in-flight flush before the process teardown exits", async () => {
    let release!: () => void;
    const flushed = new Promise<void>((resolve) => {
      release = resolve;
    });
    const codes: number[] = [];
    const teardown = createRelayAnalyticsTeardown(
      { flush: () => flushed },
      (_exit, onExit) => onExit(0),
      { timeoutMs: 5_000 },
    );

    const exited = new Promise<void>((resolve) => {
      teardown(Exit.void, (code) => {
        codes.push(code);
        resolve();
      });
    });

    await Promise.resolve();
    expect(codes).toEqual([]);

    release();
    await exited;

    expect(codes).toEqual([0]);
  });

  it("logs a flush failure and still completes the teardown", async () => {
    const failures: string[] = [];
    const teardown = createRelayAnalyticsTeardown(
      { flush: () => Promise.reject(new Error("posthog down")) },
      (_exit, onExit) => onExit(1),
      {
        timeoutMs: 5_000,
        error: (message, cause) => failures.push(`${message}: ${String(cause)}`),
      },
    );

    const code = await new Promise<number>((resolve) => {
      teardown(Exit.void, resolve);
    });

    expect(code).toBe(1);
    expect(failures).toHaveLength(1);
    expect(failures[0]).toContain("posthog down");
  });

  it("bounds a hung flush so it cannot hold the process open", async () => {
    const failures: string[] = [];
    const teardown = createRelayAnalyticsTeardown(
      { flush: () => new Promise<void>(() => {}) },
      (_exit, onExit) => onExit(0),
      { timeoutMs: 5, error: (message) => failures.push(message) },
    );

    const code = await new Promise<number>((resolve) => {
      teardown(Exit.void, resolve);
    });

    expect(code).toBe(0);
    expect(failures).toHaveLength(1);
    expect(failures[0]).toContain("still running after 5ms");
  });

  it("hashes different deployments distinctly", () => {
    expect(hashDeploymentId(licenseId)).not.toBe(hashDeploymentId("mtx_lic_another"));
  });

  it("renders a deployment hash as a 32-byte hex digest", () => {
    expect(hashDeploymentId(licenseId)).toMatch(/^[0-9a-f]{64}$/);
  });
});
