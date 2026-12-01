import { Effect, Layer, Option } from "effect";
import { FetchHttpClient, HttpClient } from "effect/http";
import { Db, Env, R2, schema } from "@mattrax/enterprise-core";
import {
  EnterpriseAuth,
  EnterpriseErrorDiagnostics,
  EnterpriseService as EnterpriseServiceTag,
  ApplicationStoreService,
  ApplicationStorefrontService,
} from "@mattrax/enterprise-domain";
import type { EnterpriseServiceContract } from "@mattrax/enterprise-domain";
import { ApnsService } from "@mattrax/apns";
import { createEnterpriseService } from "./enterpriseHandlers.js";
import type { AssembledEnterpriseService } from "./enterpriseHandlers.js";
import { makeApplicationStoreService } from "./appStore.js";
import type {
  EnterpriseAnalyticsConfig,
  EnterpriseAppleConfig,
  EnterpriseApplicationsConfig,
  EnterpriseBillingConfig,
  EnterpriseDeploymentMode,
  EnterpriseDirectoryConfig,
  EnterpriseEmailConfig,
  EnterpriseOperationsConfig,
  EnterpriseRuntimeConfig,
  EnterpriseSoftwareUpdatesConfig,
  EnterpriseWindowsConfig,
} from "./enterpriseHandlers.js";
import { BillingService } from "@mattrax/enterprise-billing";
import { AzureGraph } from "@mattrax/azure-graph";
import { SoftwareUpdateCache, StorageUsageCache } from "@mattrax/enterprise-backend";

/**
 * A Worker rebuilds the service graph per request, so a cache owned by the
 * graph never hits. Keep the scan cache at module scope; it is tenant-keyed and
 * bounded, and is shared by every request in the isolate/process.
 */
const processStorageUsageCache = new StorageUsageCache();

/**
 * Deployment-owned options, grouped by the same concerns as the assembled
 * runtime config. The layer supplies the groups it owns from context (database,
 * auth, storage, APNs and the request-scoped caches); tests pass the same
 * `EnterpriseRuntimeConfig` shape directly to `createEnterpriseService`.
 */
export type EnterpriseServiceOptions = {
  /** `hosted` selects the Cloud deployment mode; everything else is self-hosted. */
  readonly deployment?: { readonly hosted?: boolean };
  readonly billing?: EnterpriseBillingConfig;
  /**
   * Explicit push transport. When omitted the layer reads {@link ApnsService}
   * from context. A Node host passes a direct HTTP/2 transport here; the
   * Cloudflare Worker keeps the relay supplied by the app layer.
   */
  readonly apns?: ApnsService.Service;
  readonly apple?: Omit<
    EnterpriseAppleConfig,
    "cloudAppleVendorCert" | "cloudAppleVendorKey" | "apns"
  >;
  readonly windows?: EnterpriseWindowsConfig;
  readonly softwareUpdates?: Omit<EnterpriseSoftwareUpdatesConfig, "cache">;
  readonly email?: EnterpriseEmailConfig;
  readonly analytics?: EnterpriseAnalyticsConfig;
  readonly directory?: Pick<
    EnterpriseDirectoryConfig,
    "azureClientId" | "googleWorkspace" | "entraConsentRevocationTimeoutMs"
  >;
  readonly applications?: EnterpriseApplicationsConfig;
  readonly operations?: Pick<
    EnterpriseOperationsConfig,
    "webhookTimeoutMs" | "webhookAddressLookup" | "webhookDestinationCache" | "webhookDestination"
  >;
};

type ServiceMethodRequirements<S> = {
  [K in keyof S]: S[K] extends (...args: never[]) => Effect.Effect<unknown, unknown, infer R>
    ? R
    : never;
}[keyof S];

type Equal<A, B> =
  (<T>() => T extends A ? 1 : 2) extends <T>() => T extends B ? 1 : 2 ? true : false;

type Expect<T extends true> = T;

type AssembledService = AssembledEnterpriseService;

/**
 * Every method must be callable without asking the route for another service.
 * The deployment services the app layer owns (R2, HttpClient and Android
 * delivery) are stripped by `wrapServiceErrors`; any other requirement is a
 * missing dependency and fails this guard.
 */
export type EveryServiceMethodNeedsNoService = Expect<
  Equal<ServiceMethodRequirements<AssembledService>, never>
>;

type MethodArity<F> = F extends (...args: infer P) => infer _R
  ? ({ [K in keyof P]-?: P[K] } & ReadonlyArray<unknown>)["length"]
  : never;

type ServiceArityMismatches = {
  [K in keyof EnterpriseServiceContract<never>]: Equal<
    MethodArity<AssembledService[K]>,
    MethodArity<EnterpriseServiceContract<never>[K]>
  > extends true
    ? never
    : K;
}[keyof EnterpriseServiceContract<never>];

/**
 * Every implementation keeps exactly the argument tuple the contract declares.
 * Assignability alone would let a method drop a trailing parameter, which the
 * handler would then pass and the implementation would silently ignore.
 */
export type EveryServiceMethodHasExactArity = Expect<Equal<ServiceArityMismatches, never>>;

export const EnterpriseService = (options: EnterpriseServiceOptions = {}) =>
  Layer.unwrap(
    Effect.gen(function* () {
      const db = yield* Db;
      const env = yield* Env;
      const auth = yield* EnterpriseAuth;
      const billing = Option.getOrUndefined(yield* Effect.serviceOption(BillingService));
      const r2 = yield* R2;
      const softwareUpdateCache = yield* SoftwareUpdateCache;
      const errorDiagnostics = yield* EnterpriseErrorDiagnostics;
      const httpClient = yield* HttpClient.HttpClient;
      const apns = options.apns ?? (yield* ApnsService);
      const azureGraph = Option.getOrUndefined(yield* Effect.serviceOption(AzureGraph));
      const applicationStore =
        options.applications?.applicationStore ??
        Option.getOrUndefined(yield* Effect.serviceOption(ApplicationStoreService)) ??
        makeApplicationStoreService(options.apple?.appleApi);

      const mode: EnterpriseDeploymentMode = options.deployment?.hosted ? "hosted" : "self-hosted";

      const authSecret = env.authSecret;

      if (!authSecret) {
        return yield* Effect.die(
          new Error("AUTH_SECRET must be configured for a hosted or self-hosted deployment."),
        );
      }

      const appleProfileSigning =
        options.apple?.profileSigning ??
        (env.appleProfileSigningCert || env.appleProfileSigningKey || env.appleProfileSigningChain
          ? {
              certificatePem: env.appleProfileSigningCert,
              privateKeyPem: env.appleProfileSigningKey,
              chainPem: env.appleProfileSigningChain,
            }
          : undefined);

      const runtimeConfig: EnterpriseRuntimeConfig = {
        deployment: { mode, origin: env.origin },
        database: { db, schema, supportsSetBasedPolicySummary: true },
        auth: {
          mode,
          service: auth,
          secret: authSecret,
        },
        storage: { r2, usageCache: processStorageUsageCache },
        billing: {
          operations: billing ?? options.billing?.operations,
          planLimits: options.billing?.planLimits,
        },
        apple: {
          ...options.apple,
          apns,
          cloudAppleVendorCert: env.cloudAppleVendorCert,
          cloudAppleVendorKey: env.cloudAppleVendorKey,
          profileSigning: appleProfileSigning,
        },
        windows: options.windows,
        softwareUpdates: {
          ...options.softwareUpdates,
          httpClient: options.softwareUpdates?.httpClient ?? httpClient,
          cache: softwareUpdateCache,
        },
        email: options.email,
        analytics: options.analytics,
        directory: {
          azureGraph,
          azureClientId: options.directory?.azureClientId,
          googleWorkspace: options.directory?.googleWorkspace,
          entraConsentRevocationTimeoutMs: options.directory?.entraConsentRevocationTimeoutMs,
        },
        applications: { applicationStore },
        operations: {
          errorDiagnostics,
          webhookTimeoutMs: options.operations?.webhookTimeoutMs,
          webhookAddressLookup: options.operations?.webhookAddressLookup,
          webhookDestinationCache: options.operations?.webhookDestinationCache,
          webhookDestination: options.operations?.webhookDestination,
        },
      };

      const service = createEnterpriseService(runtimeConfig);

      return Layer.mergeAll(
        Layer.succeed(EnterpriseServiceTag, service),
        Layer.succeed(
          ApplicationStorefrontService,
          ApplicationStorefrontService.of({
            refresh: (...args) => service.refreshApplicationStorefronts(...args),
          }),
        ),
      );
    }),
  ).pipe(Layer.provide(FetchHttpClient.layer));
