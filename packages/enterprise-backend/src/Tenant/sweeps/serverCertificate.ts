import { Effect } from "effect";
import { Db } from "@mattrax/enterprise-core";
import type { ServerCertificateInfo } from "@mattrax/enterprise-domain";
import { runServerCertificateCheck } from "../../Scep/serverCertificate.ts";
import type { ServerCertificateProbe } from "../../Scep/serverCertificate.ts";

export type ServerCertificateSweepOptions = {
  /** Injectable clock for tests. Defaults to `new Date()`. */
  readonly now?: Date;
  /**
   * Public origin whose TLS certificate is reviewed on a schedule (for example
   * `https://e.mattrax.app`). Omit it to skip the probe, which is what a host
   * without an HTTPS origin (local development) does.
   */
  readonly serverCertificateOrigin?: string;
  /** Minimum minutes between origin certificate probes. Defaults to 60. */
  readonly serverCertificateIntervalMinutes?: number;
  /** Injectable TLS probe for tests. */
  readonly serverCertificateProbe?: ServerCertificateProbe;
};

export type ServerCertificateSweepResult = {
  /** Whether this run probed the origin; false when throttled or skipped. */
  readonly checked: boolean;
  /** Latest observation, reused by credential issuance in the same run. */
  readonly state: ServerCertificateInfo | null;
};

/**
 * Review the deployment origin's TLS certificate.
 *
 * The probe is throttled, so the hourly cron can call it unconditionally while
 * a manual daily run reuses a fresh observation. A failure is recorded rather
 * than thrown: the rest of maintenance must still run.
 */
export const runServerCertificateSweep = (
  options: ServerCertificateSweepOptions = {},
): Effect.Effect<ServerCertificateSweepResult, unknown, Db> =>
  Effect.gen(function* () {
    const db = yield* Db;
    const now = options.now ?? new Date();

    if (!options.serverCertificateOrigin) return { checked: false, state: null };

    return yield* runServerCertificateCheck(db, {
      origin: options.serverCertificateOrigin,
      now,
      intervalMinutes: options.serverCertificateIntervalMinutes,
      probe: options.serverCertificateProbe,
    }).pipe(
      Effect.catch((error) =>
        Effect.logError("Origin TLS certificate check failed", { error }).pipe(
          Effect.as({ checked: false, state: null as ServerCertificateInfo | null }),
        ),
      ),
    );
  });
