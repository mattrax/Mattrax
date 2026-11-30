import { Effect, Exit } from "effect";
import { Db } from "@mattrax/enterprise-core";
import type { ServerCertificateInfo } from "@mattrax/enterprise-domain";
import type { EnterpriseDb } from "../../schema.ts";
import { sweepCredentialIssuance } from "../../Device/credentialIssuance.ts";
import type { DomainCertificateRequester } from "../../Device/credentialIssuance.ts";
import { runServerCertificateCheck } from "../../Scep/serverCertificate.ts";
import type { ServerCertificateProbe } from "../../Scep/serverCertificate.ts";

export type CredentialIssuanceSweepOptions = {
  /** Injectable clock for tests. Defaults to `new Date()`. */
  readonly now?: Date;
  /**
   * Detect credentials and the deployment domain that have no certificate and
   * trigger issuance. Defaults to true. A missing tenant SCEP CA is generated
   * when the tenant has active devices; a missing APNs certificate starts the
   * manual flow by generating the pending CSR key.
   */
  readonly credentialIssuance?: boolean;
  /** Application secret used to seal generated keys. */
  readonly authSecret?: string;
  /**
   * Host hook used to request a certificate for a deployment origin whose TLS
   * probe observed none. Omit it on platforms that renew the origin out of band
   * (Cloudflare, or an operator-managed proxy); the run then only reports it.
   */
  readonly requestDomainCertificate?: DomainCertificateRequester;
  /**
   * Public origin whose TLS certificate is reviewed when this sweep is run on
   * its own. The orchestrator normally supplies the observation from
   * `runServerCertificateSweep`, so this is only probed when no observation is
   * passed. Omit it to skip the origin part, which is what a host without an
   * HTTPS origin does.
   */
  readonly serverCertificateOrigin?: string;
  /** Minimum minutes between origin certificate probes. Defaults to 60. */
  readonly serverCertificateIntervalMinutes?: number;
  /** Injectable TLS probe for tests when this sweep probes on its own. */
  readonly serverCertificateProbe?: ServerCertificateProbe;
};

export type CredentialIssuanceSweepResult = {
  /** Tenant SCEP CAs generated because the tenant had none. */
  readonly scepCasIssued: number;
  /** Tenants whose SCEP CA could not be generated; retried next run. */
  readonly scepCasFailed: number;
  /** Active Apple tenants with no APNs certificate. */
  readonly missingApnsCertificates: number;
  /** Pending APNs CSR keys generated for those tenants. */
  readonly apnsCsrsGenerated: number;
  /** 1 when the deployment origin has no observed TLS certificate. */
  readonly missingDomainCertificates: number;
  /** 1 when the origin TLS probe failed; an outage is not a missing certificate. */
  readonly domainCertificateProbeFailed: number;
  /** Origin certificate issuance hooks that completed this run. */
  readonly domainCertificateRequests: number;
};

export type CredentialIssuanceDomain = {
  readonly origin: string;
  readonly state: ServerCertificateInfo;
};

/**
 * An origin observation supplied by a caller.
 *
 * `undefined` means the caller did not observe the origin, so this sweep probes
 * it when `serverCertificateOrigin` is set. `null` means the caller already
 * observed it and found no usable certificate, so it must not be probed again.
 */
export type CredentialIssuanceDomainObservation = CredentialIssuanceDomain | null;

/**
 * Resolve the origin observation for a standalone run. A probe failure is
 * logged and degrades to "no observation"; it must not stop CA/APNs issuance.
 */
const probeOrigin = (
  db: EnterpriseDb,
  origin: string | undefined,
  options: {
    readonly now: Date;
    readonly intervalMinutes?: number;
    readonly probe?: ServerCertificateProbe;
  },
): Effect.Effect<CredentialIssuanceDomain | undefined> =>
  Effect.gen(function* () {
    if (!origin) return undefined;

    const check = yield* runServerCertificateCheck(db, {
      origin,
      now: options.now,
      intervalMinutes: options.intervalMinutes,
      probe: options.probe,
    }).pipe(
      Effect.catch((error) =>
        Effect.logError("Origin TLS certificate check failed", { error }).pipe(
          Effect.as({ checked: false, state: null as ServerCertificateInfo | null }),
        ),
      ),
    );

    return check.state ? { origin, state: check.state } : undefined;
  });

/**
 * Missing-certificate issuance. A tenant with active devices but no SCEP CA
 * cannot sign an enrolment profile or issue a device identity, so generate it
 * here instead of waiting for the first device request. A missing APNs
 * certificate starts its manual flow by generating the pending CSR key; Apple
 * still has to sign the certificate. An origin with no observed certificate is
 * handed to the host's issuance hook.
 *
 * Failures are isolated per tenant and retried by the next run. The whole step
 * is bounded and exited here so a hanging host hook cannot abort the rest of
 * maintenance.
 */
export const runCredentialIssuanceSweep = (
  options: CredentialIssuanceSweepOptions = {},
  domain?: CredentialIssuanceDomainObservation,
): Effect.Effect<CredentialIssuanceSweepResult, unknown, Db> =>
  Effect.gen(function* () {
    const db = yield* Db;
    const now = options.now ?? new Date();
    const result = {
      scepCasIssued: 0,
      scepCasFailed: 0,
      missingApnsCertificates: 0,
      apnsCsrsGenerated: 0,
      missingDomainCertificates: 0,
      domainCertificateProbeFailed: 0,
      domainCertificateRequests: 0,
    };

    if (options.credentialIssuance === false) return result;

    // Standalone callers get the same missing-domain reporting as the daily
    // orchestrator: without a supplied observation, probe the configured origin
    // here. `null` means the caller already probed and saw no certificate.
    const observedDomain =
      domain === null
        ? undefined
        : (domain ??
          (yield* probeOrigin(db, options.serverCertificateOrigin, {
            now,
            intervalMinutes: options.serverCertificateIntervalMinutes,
            probe: options.serverCertificateProbe,
          })));

    const issuanceExit = yield* Effect.suspend(() =>
      sweepCredentialIssuance(db, {
        now,
        authSecret: options.authSecret,
        domain: observedDomain,
        requestDomainCertificate: options.requestDomainCertificate,
      }),
    ).pipe(Effect.timeout("30 seconds"), Effect.exit);

    if (Exit.isFailure(issuanceExit)) {
      yield* Effect.logError("Credential issuance sweep failed", issuanceExit.cause);

      return result;
    }

    const issuance = issuanceExit.value;

    result.scepCasIssued = issuance.scepCasIssued;
    result.scepCasFailed = issuance.scepCasFailed;
    result.missingApnsCertificates = issuance.missingApnsCertificates;
    result.apnsCsrsGenerated = issuance.apnsCsrsGenerated;
    result.missingDomainCertificates = issuance.missingDomainCertificates;
    result.domainCertificateProbeFailed = issuance.domainCertificateProbeFailed;
    result.domainCertificateRequests = issuance.domainCertificateRequests;

    return result;
  });
