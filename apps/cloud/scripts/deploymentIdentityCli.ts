import { Effect } from "effect";
import type {
  DeploymentIdentityClientError,
  DeploymentIdentityInput,
} from "@mattrax/enterprise-billing";
import { makeDeploymentIdentityClient } from "@mattrax/enterprise-billing";

/**
 * Registration step shared by the operator CLI and its test.
 *
 * Passing the platform `fetch` explicitly matters: `Effect.runPromise` alone
 * has no HttpClient service in scope, so a client without it would fail with
 * "The deployment identity HTTP client is not configured." before touching the
 * network.
 */
export const registerDeploymentIdentityForRotation = (input: {
  readonly servicesUrl: string;
  readonly licenseKey: string;
  readonly fetch: typeof globalThis.fetch;
  readonly origin: string;
  readonly identity: DeploymentIdentityInput;
  readonly previousFingerprint?: string | null;
}): Effect.Effect<
  { readonly status: "ok"; readonly fingerprint: string; readonly deploymentId: string },
  DeploymentIdentityClientError
> =>
  makeDeploymentIdentityClient({
    url: input.servicesUrl.replace(/\/+$/, ""),
    licenseKey: input.licenseKey,
    fetch: input.fetch,
  }).register({
    origin: input.origin,
    identity: input.identity,
    previousFingerprint: input.previousFingerprint ?? null,
  });
