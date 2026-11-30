import { Effect, ManagedRuntime } from "effect";
import { LoginAttemptBackground, makeGoogleTokenCache } from "@mattrax/cloud-services";
import type { WaitUntilContext } from "@mattrax/cloud-services";
import { makeAzureGraphTokenCache } from "@mattrax/azure-graph";
import {
  BackgroundDelivery,
  BackgroundDeliveryKeepAlive,
  BackgroundDeliveryLive,
} from "@mattrax/mdm-core";
import type { BackgroundDeliveryOptions } from "@mattrax/mdm-core";

/**
 * The platform context subset lives in `@mattrax/cloud-services` so Node hosts
 * and their tests do not need the Worker globals. The Worker entry (`app.ts`)
 * carries the type-level proof that it matches Workers' `ExecutionContext`.
 */
export type {
  CloudflareExecutionContext,
  RuntimeExecutionContext,
  WaitUntilContext,
} from "@mattrax/cloud-services";

/**
 * Provider state that is safe to share across rebuilt request graphs.
 *
 * These caches hold only serializable tokens. Database sockets and HTTP
 * transports stay inside each request's layer.
 */
export const hostedRuntimeCaches = {
  azureGraph: makeAzureGraphTokenCache(),
  google: makeGoogleTokenCache(),
} as const;

export const hostedAzureGraphOptions = {
  tokenCache: hostedRuntimeCaches.azureGraph,
} as const;

export const hostedAndroidManagementOptions = {
  tokenCache: hostedRuntimeCaches.google,
} as const;

export const hostedAndroidRouteOptions = {
  sharedJwks: true,
} as const;

/**
 * The delivery queue owned by a host that caches its service graph.
 *
 * A Worker rebuilds the graph for every request and cannot reuse request-bound
 * I/O (MySQL, `HttpClient`, AsyncLocalStorage) from another invocation. Queue
 * workers inherit the context of the graph that started them, so a Worker must
 * keep the queue inside each request graph instead. Returning `undefined` here
 * makes the graph build its own scoped queue.
 *
 * Dispose the runtime to drain the queue. Resolve its service before disposal:
 * once disposed, the runtime rejects further effects, and a previously captured
 * service only observes the ended queue.
 */
export const hostedBackgroundDeliveryRuntime = (
  cacheHandler: boolean,
  options?: BackgroundDeliveryOptions,
): ManagedRuntime.ManagedRuntime<BackgroundDelivery, never> | undefined =>
  cacheHandler ? ManagedRuntime.make(BackgroundDeliveryLive(options)) : undefined;

/**
 * Tie queued delivery jobs to the Worker invocation. Every accepted job gets a
 * promise that resolves when it settles, so `waitUntil` keeps the isolate alive
 * without delaying the response.
 */
export const backgroundDeliveryKeepAlive = (ctx: WaitUntilContext) =>
  BackgroundDeliveryKeepAlive.of({
    track: (work) => ctx.waitUntil(work),
  });

/**
 * Tie the sign-in audit write to the invocation. A client abort interrupts the
 * request fiber, not this work, so a completed sign-in still leaves its row.
 */
export const loginAttemptBackground = (ctx: WaitUntilContext) =>
  LoginAttemptBackground.of({
    run: (work) => ctx.waitUntil(Effect.runPromise(work)),
  });
