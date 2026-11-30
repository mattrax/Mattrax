import { Schema } from "effect";

/**
 * The public PostHog configuration the SSR shell injects into
 * `window.__MATTRAX_POSTHOG__`.
 *
 * One schema is the contract for the server that builds it, the document that
 * serialises it and the browser client that reads it back after hydration.
 * Nothing secret belongs here: the project key is public and `host` is the
 * ingestion endpoint.
 */
export const PostHogBrowserConfig = Schema.Struct({
  key: Schema.String,
  host: Schema.String,
  /** `production`, `preview` or `development`; matches the API's environment tag. */
  environment: Schema.optional(Schema.String),
  /** Deployment that served the document, attached to every browser event. */
  release: Schema.optional(Schema.String),
  deploymentId: Schema.optional(Schema.String),
});

export type PostHogBrowserConfig = typeof PostHogBrowserConfig.Type;

/** Decode the injected config, treating any malformed value as analytics disabled. */
export const decodePostHogBrowserConfig = Schema.decodeUnknownOption(PostHogBrowserConfig);
