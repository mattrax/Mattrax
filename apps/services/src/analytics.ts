import { createHash, randomUUID } from "node:crypto";
import type { AnalyticsClient } from "@mattrax/cloud-services/analytics";
import { createRequestAnalytics } from "@mattrax/cloud-services/analytics";
import type { Runtime } from "effect";

/**
 * Deployment-identity analytics for the hosted APNs relay.
 *
 * The relay is the one place that sees both Cloud and self-hosted push traffic,
 * so it is where a "who is using the relay" signal belongs. PostHog receives
 * one event per relayed push, identified by a SHA-256 hash of the deployment
 * licence id. The raw licence id, push token, certificates, tenant ids and
 * request bodies never leave the process.
 *
 * Analytics is opt-in: without `POSTHOG_KEY` every call is a no-op and the
 * relay never constructs a client.
 */

export type RelayAnalyticsAuth =
  | { readonly kind: "licensed"; readonly licenseId: string }
  | { readonly kind: "shared-secret" };

export type RelayAnalyticsConfig = {
  readonly key?: string;
  readonly host?: string;
  readonly environment?: string;
  readonly release?: string;
  /** Test seam; production builds the client from `key`. */
  readonly client?: AnalyticsClient;
  readonly fetch?: typeof globalThis.fetch;
  readonly warn?: (message: string) => void;
};

export type RelayAnalytics = {
  readonly enabled: boolean;
  /** Best-effort; never throws and never delays the relay response. */
  push(auth: RelayAnalyticsAuth, outcome: "ok" | "error"): void;
  /** Wait for flushes started before this call. Never rejects; bounded. */
  flush(): Promise<void>;
};

/**
 * Stable pseudonym for a deployment. Licence ids are random UUIDs, so a plain
 * SHA-256 is not reversible to an identifying value and needs no extra secret.
 */
export const hashDeploymentId = (licenseId: string): string =>
  createHash("sha256").update(licenseId).digest("hex");

export type RelayAnalyticsTeardownOptions = {
  /** How long an in-flight flush may hold up process exit. */
  readonly timeoutMs?: number;
  readonly error?: (message: string, cause: unknown) => void;
};

/**
 * Process teardown that drains relay analytics before the exit callback runs.
 *
 * The relay answers 204 before the PostHog flush finishes, so signal-driven
 * shutdown would otherwise kill an in-flight delivery. The wait is bounded: an
 * unreachable PostHog must not stop the process from exiting. A failed or
 * abandoned drain is logged and never swallows the real exit code.
 */
export const createRelayAnalyticsTeardown = (
  analytics: Pick<RelayAnalytics, "flush">,
  defaultTeardown: Runtime.Teardown,
  { timeoutMs = 5_000, error = console.error }: RelayAnalyticsTeardownOptions = {},
): Runtime.Teardown => {
  return (exit, onExit) => {
    let timer: ReturnType<typeof setTimeout> | undefined;

    const timeout = new Promise<"timeout">((resolve) => {
      timer = setTimeout(() => resolve("timeout"), timeoutMs);
      timer.unref();
    });

    const drained = analytics.flush().then(
      () => "drained" as const,
      (error_: unknown) => {
        error("mattrax services: relay analytics flush failed", error_);

        return "failed" as const;
      },
    );

    void Promise.race([drained, timeout]).then((outcome) => {
      if (timer) clearTimeout(timer);

      if (outcome === "timeout")
        error(
          `mattrax services: relay analytics flush still running after ${timeoutMs}ms; exiting without it`,
          undefined,
        );

      defaultTeardown(exit, onExit);
    });
  };
};

/** Hosted Cloud authenticates the relay with SERVICES_TOKEN; it has no deployment id. */
const sharedSecretIdentity = "relay:shared-secret";

/**
 * Best-effort cap for relay sessions whose flush has not settled. A relay at
 * high volume with an unavailable PostHog must not grow this set unbounded.
 */
export const MAX_RELAY_ANALYTICS_IN_FLIGHT = 64;

export const createRelayAnalytics = (config: RelayAnalyticsConfig = {}): RelayAnalytics => {
  const key = config.key?.trim();
  const enabled = Boolean(config.client || key);
  // A 204 is sent as soon as the push is relayed, so the flush runs after the
  // response. Track it here: shutdown (or a test) can then wait for delivery
  // instead of losing the event when the process stops.
  const inFlight = new Set<Promise<void>>();

  const track = (work: Promise<void>): void => {
    const tracked: Promise<void> = work
      .catch((error: unknown) => {
        config.warn?.(`PostHog relay flush failed: ${String(error)}`);
      })
      .finally(() => {
        inFlight.delete(tracked);
      });

    if (inFlight.size >= MAX_RELAY_ANALYTICS_IN_FLIGHT) {
      // The promise is still observed by the catch above; only shutdown
      // tracking is dropped under sustained provider pressure.
      config.warn?.(
        `PostHog relay analytics dropped shutdown tracking after ${MAX_RELAY_ANALYTICS_IN_FLIGHT} in-flight flushes`,
      );

      return;
    }

    inFlight.add(tracked);
  };

  return {
    enabled,
    push: (auth, outcome) => {
      if (!enabled) return;

      const deploymentId = auth.kind === "licensed" ? hashDeploymentId(auth.licenseId) : undefined;

      const session = createRequestAnalytics({
        key,
        host: config.host,
        environment: config.environment,
        release: config.release,
        lib: "mattrax-services",
        deploymentId,
        requestId: randomUUID(),
        method: "POST",
        path: "/v1/apns/push",
        headers: {},
        client: config.client,
        fetch: config.fetch,
        warn: config.warn,
      });

      session.identify({ userId: deploymentId ?? sharedSecretIdentity });
      session.capture("apns_relay_push", {
        deployment_kind: auth.kind,
        outcome,
      });

      // The HTTP response must not wait on PostHog; the helper already catches
      // delivery failures and reports them through `warn`. The promise is
      // tracked so a shutdown can drain it with `flush()`.
      track(session.flush());
    },
    flush: async () => {
      // One snapshot bounds the drain: a provider that never settles cannot
      // hold shutdown open while new flushes keep arriving.
      if (inFlight.size > 0) await Promise.all(Array.from(inFlight));
    },
  };
};
