/**
 * The platform context subset the shared runtime needs.
 *
 * Cloudflare's `ExecutionContext` is a global from the Worker type bundle, so
 * it is not available to a platform-neutral package such as this one. The
 * structural shape is defined once here; the Worker entry asserts (at type
 * level) that this is exactly `Pick<ExecutionContext, "waitUntil" |
 * "passThroughOnException">`, and every Node host reuses the same definition.
 */
export type CloudflareExecutionContext = {
  readonly waitUntil: (promise: Promise<unknown>) => void;
  readonly passThroughOnException: () => void;
};

/**
 * A host context as seen by the runtime. The Node host adds an abort signal
 * that a Worker invocation does not expose; the optional member keeps a plain
 * Worker `ExecutionContext` assignable without a cast.
 */
export type RuntimeExecutionContext = CloudflareExecutionContext & {
  readonly signal?: AbortSignal;
};

/** The narrower shape for callbacks that only schedule background work. */
export type WaitUntilContext = Pick<CloudflareExecutionContext, "waitUntil">;
