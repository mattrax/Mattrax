import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import { BackgroundDelivery } from "@mattrax/mdm-core";
import {
  backgroundDeliveryKeepAlive,
  hostedAndroidManagementOptions,
  hostedAndroidRouteOptions,
  hostedAzureGraphOptions,
  hostedBackgroundDeliveryRuntime,
  hostedRuntimeCaches,
  loginAttemptBackground,
} from "./runtimeWiring.js";

describe("hosted runtime cache wiring", () => {
  it("passes each request keep-alive to ctx.waitUntil without wrapping it", () => {
    const tracked: Array<Promise<unknown>> = [];
    const keepAlive = backgroundDeliveryKeepAlive({
      waitUntil: (work) => {
        tracked.push(work);
      },
    });
    const first = Promise.resolve("first");
    const second = Promise.resolve("second");

    keepAlive.track(first);
    keepAlive.track(second);

    expect(tracked).toEqual([first, second]);
  });

  it("forwards the sign-in audit write to waitUntil", () => {
    const tracked: Array<Promise<unknown>> = [];
    const background = loginAttemptBackground({
      waitUntil: (work) => {
        tracked.push(work);
      },
    });

    background.run(Effect.void);

    expect(tracked).toHaveLength(1);
  });

  it("shares the isolate token caches with the layers that use them", () => {
    expect(hostedAzureGraphOptions.tokenCache).toBe(hostedRuntimeCaches.azureGraph);
    expect(hostedAndroidManagementOptions.tokenCache).toBe(hostedRuntimeCaches.google);
    expect(hostedAzureGraphOptions.tokenCache).not.toBe(hostedRuntimeCaches.google);
  });

  it("enables the shared Pub/Sub key set for hosted Android routes", () => {
    expect(hostedAndroidRouteOptions).toEqual({ sharedJwks: true });
  });

  it("only owns a delivery queue when the host caches its service graph", async () => {
    // A Worker rebuilds per request; queue workers would inherit request-bound
    // I/O, so the graph must build its own queue instead.
    expect(hostedBackgroundDeliveryRuntime(false)).toBeUndefined();

    const first = hostedBackgroundDeliveryRuntime(true);
    const second = hostedBackgroundDeliveryRuntime(true);

    if (!first || !second) throw new Error("cached hosts did not get a delivery runtime");

    try {
      const firstQueue = await first.runPromise(BackgroundDelivery);
      const secondQueue = await second.runPromise(BackgroundDelivery);

      // Equal options in independent host scopes still get independent queues.
      expect(firstQueue).not.toBe(secondQueue);
    } finally {
      await first.dispose();
      await second.dispose();
    }
  });
});
