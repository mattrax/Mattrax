import { AuditId, DeviceId, InvitationId, JobId, MemberId, ScepCaId, TenantId, openSecret, sealSecret } from "@mattrax/crypto";
import { Effect } from "effect";
import { and, eq, inArray } from "drizzle-orm";
import { R2, schema } from "@mattrax/enterprise-core";
import { CUTOVER_MAX_AUDIT_ROWS } from "@mattrax/enterprise-domain";
import type {
  CutoverImportResponse,
  CutoverNeedsReissue,
  CutoverPayload,
  CutoverSectionSelection,
} from "@mattrax/enterprise-domain";
import { describeScepCa, importScepCa, sealCaPrivateKey } from "@mattrax/scep";
import { buildTenantCutover, TenantCutoverError } from "./cutover.ts";
import { analyze, decodeCutover, loadExistingState, roleForMember } from "./cutoverImport.ts";
import type { CutoverTarget } from "./cutoverImport.ts";
import {
  assertNoActiveTenantJob,
  enqueueTenantJob,
  updateTenantJobStep,
  withTenantJobHeartbeat,
} from "./jobs.ts";
import type { TenantJobConflict } from "./jobs.ts";
import type { TenantJobRow } from "./jobs.ts";
import {
  initialRestoreCursor,
  restoreApplied,
  restoreIdsFor,
  restoreScopedId,
  runRestoreStep,
} from "./tenantRestoreApply.ts";
import type { RestoreCursor } from "./tenantRestoreApply.ts";
import { parseTenantRestoreBundle, redactAuditObjectKeys } from "./tenantRestore.ts";
import type { TenantRestoreTransaction } from "./tenantRestore.ts";
import type { ParsedBundle } from "./tenantRestore.ts";
import type { EnterpriseDb } from "../schema.ts";

export const cutoverJobArchiveKey = (organizationId: string, jobId: string): string =>
  `jobs/${organizationId}/${jobId}/cutover.json`;

export type CutoverJobInput = {
  readonly action: "export" | "import";
  readonly archiveKey?: string;
  readonly passphraseSealed?: string;
  readonly sections?: CutoverSectionSelection;
  readonly origin?: string;
  readonly deploymentId?: string;
  readonly confirm?: string;
  readonly mode?: "new" | "existing";
  readonly targetDeploymentId?: string;
  readonly targetOrigin?: string;
  readonly allowCrossDeployment?: boolean;
  readonly replaceConfiguration?: boolean;
  readonly replaceScepCa?: boolean;
  readonly replaceEscrowKey?: boolean;
  readonly deviceConflicts?: "fail" | "skip";
  readonly needsReissue?: ReadonlyArray<CutoverNeedsReissue>;
};

export type CutoverJobState = {
  readonly phase:
    | "devices"
    | "config"
    | "deviceMemberships"
    | "scep"
    | "members"
    | "invitations"
    | "audit"
    | "finalize"
    | "done";
  readonly offset: number;
  readonly configCursor: RestoreCursor | null;
  readonly counts: {
    readonly groups: number;
    readonly policies: number;
    readonly applications: number;
    readonly preRegistrations: number;
    readonly members: number;
    readonly invitations: number;
    readonly devices: number;
    readonly deviceSecrets: number;
    readonly groupMemberships: number;
    readonly certificates: number;
    readonly auditEntries: number;
    readonly scepCa: boolean;
    readonly escrowKey: boolean;
  };
  readonly skipped: {
    readonly members: number;
    readonly invitations: number;
    readonly devices: number;
    readonly deviceSecrets: number;
    readonly certificates: number;
    readonly auditEntries: number;
  };
  readonly applicationsWithoutFiles: number;
};

const initialCutoverState = (): CutoverJobState => ({
  phase: "devices",
  offset: 0,
  configCursor: null,
  counts: {
    groups: 0,
    policies: 0,
    applications: 0,
    preRegistrations: 0,
    members: 0,
    invitations: 0,
    devices: 0,
    deviceSecrets: 0,
    groupMemberships: 0,
    certificates: 0,
    auditEntries: 0,
    scepCa: false,
    escrowKey: false,
  },
  skipped: {
    members: 0,
    invitations: 0,
    devices: 0,
    deviceSecrets: 0,
    certificates: 0,
    auditEntries: 0,
  },
  applicationsWithoutFiles: 0,
});

const CUTOVER_CHUNK = 50;

const nextPhase = (state: CutoverJobState, phase: CutoverJobState["phase"]): CutoverJobState => ({
  ...state,
  phase,
  offset: 0,
});

/** Queue an encrypted cutover archive build. */
export const enqueueTenantCutoverExport = (
  db: EnterpriseDb,
  organizationId: string,
  options: {
    readonly passphrase: string;
    readonly sections?: CutoverSectionSelection;
    readonly origin: string;
    readonly deploymentId: string;
    readonly requestedByAccountId: string | null;
    readonly authSecret: string;
    readonly now?: Date;
  },
): Effect.Effect<{ jobId: string }, unknown> =>
  Effect.gen(function* () {
    const passphraseSealed = yield* Effect.tryPromise({
      try: () => sealSecret(options.authSecret, options.passphrase),
      catch: () => new Error("Could not seal the archive passphrase"),
    });

    const job = yield* enqueueTenantJob(db, {
      organizationId,
      kind: "cutover",
      input: {
        action: "export",
        passphraseSealed,
        sections: options.sections ?? null,
        origin: options.origin,
        deploymentId: options.deploymentId,
      },
      requestedByAccountId: options.requestedByAccountId,
      ...(options.now === undefined ? {} : { now: options.now }),
    });

    return { jobId: job.id };
  });

/**
 * Queue a cutover import. Validation, conflict analysis and (for a new target)
 * tenant creation happen before the job is visible, so the caller still gets
 * deterministic precondition errors; the long write is chunked.
 */
export const enqueueTenantCutoverImport = (
  db: EnterpriseDb,
  options: {
    readonly archive: string;
    readonly passphrase: string;
    readonly confirm: string;
    readonly target: CutoverTarget;
    readonly actor: { readonly accountId: string; readonly email: string };
    readonly targetDeploymentId: string;
    readonly targetOrigin: string;
    readonly authSecret: string;
    readonly allowCrossDeployment?: boolean;
    readonly replaceConfiguration?: boolean;
    readonly replaceScepCa?: boolean;
    readonly replaceEscrowKey?: boolean;
    readonly deviceConflicts?: "fail" | "skip";
    readonly now?: Date;
  },
): Effect.Effect<{ jobId: string; organizationId: string }, TenantJobConflict | unknown, R2> =>
  Effect.gen(function* () {
    const decoded = yield* decodeCutover(options.archive, options.passphrase);
    const { payload } = decoded;

    if (options.confirm.trim() !== payload.source.slug)
      throw new TenantCutoverError({
        reason: "invalid",
        message: `Type "${payload.source.slug}" to confirm this import.`,
      });

    const analysis = yield* analyze(db, payload, {
      target: options.target,
      targetDeploymentId: options.targetDeploymentId,
      targetOrigin: options.targetOrigin,
      allowCrossDeployment: options.allowCrossDeployment,
      replaceScepCa: options.replaceScepCa,
      replaceEscrowKey: options.replaceEscrowKey,
      deviceConflicts: options.deviceConflicts,
    });

    if (analysis.crossDeployment && !options.allowCrossDeployment)
      throw new TenantCutoverError({
        reason: "conflict",
        message:
          "This archive was exported by a different deployment. Confirm the cross-deployment move explicitly.",
      });

    if (analysis.requirements.replaceConfiguration && !options.replaceConfiguration)
      throw new TenantCutoverError({
        reason: "conflict",
        message:
          "The target tenant already has configuration. Acknowledge that importing replaces it.",
      });

    if (!payload.configuration)
      throw new TenantCutoverError({
        reason: "invalid",
        message: "The archive has no configuration section.",
      });

    const now = options.now ?? new Date();
    const passphraseSealed = yield* Effect.tryPromise({
      try: () => sealSecret(options.authSecret, options.passphrase),
      catch: () => new Error("Could not seal the archive passphrase"),
    });

    const existing = options.target.kind === "existing" ? options.target.organization : null;

    if (existing) yield* assertNoActiveTenantJob(db, existing.id, "cutover");

    const escrow = payload.escrowKey;
    const parsed = existing
      ? null
      : yield* parseTenantRestoreBundle(JSON.stringify(payload.configuration), {
          escrowCertificateFingerprintSha256: escrow?.certificateFingerprintSha256 ?? null,
        });

    const id = JobId.make();
    const organizationId = existing?.id ?? TenantId.make();
    const archiveKey = cutoverJobArchiveKey(organizationId, id);
    const r2 = yield* R2;

    // Stage the archive before touching the database. A failed job insert then
    // only needs a best-effort object delete, never a tenant rollback.
    yield* r2.put(archiveKey, options.archive, {
      httpMetadata: { contentType: "application/json; charset=utf-8" },
    });

    const job = yield* db
      .transaction((tx) =>
        Effect.gen(function* () {
          if (parsed) {
            const [claimed] = yield* tx
              .select({ id: schema.organization.id })
              .from(schema.organization)
              .where(eq(schema.organization.slug, analysis.resolvedSlug))
              .limit(1);

            if (claimed)
              throw new TenantCutoverError({
                reason: "conflict",
                message: `The tenant URL "${analysis.resolvedSlug}" was claimed.`,
              });

            yield* tx.insert(schema.organization).values({
              id: organizationId,
              name: parsed.name,
              slug: analysis.resolvedSlug,
              logo: null,
              displayName: parsed.branding.displayName,
              supportEmail: options.actor.email.trim() || null,
              brandColor: parsed.branding.brandColor,
              metadata: parsed.metadata,
              createdAt: now,
              updatedAt: now,
            });

            yield* tx.insert(schema.member).values({
              id: MemberId.make(),
              organizationId,
              accountId: options.actor.accountId,
              role: "owner",
              createdAt: now,
              updatedAt: now,
            });
          }

          return yield* enqueueTenantJob(tx, {
            id,
            organizationId,
            kind: "cutover",
            input: {
              action: "import",
              archiveKey,
              passphraseSealed,
              confirm: options.confirm,
              mode: options.target.kind,
              targetDeploymentId: options.targetDeploymentId,
              targetOrigin: options.targetOrigin,
              allowCrossDeployment: analysis.crossDeployment,
              replaceConfiguration: analysis.requirements.replaceConfiguration,
              replaceScepCa: Boolean(options.replaceScepCa),
              replaceEscrowKey: Boolean(options.replaceEscrowKey),
              deviceConflicts: options.deviceConflicts ?? "fail",
              needsReissue: analysis.needsReissue,
            },
            requestedByAccountId: options.actor.accountId,
            now,
          });
        }),
      )
      .pipe(
        // The tenant, job and archive must appear together; if the database
        // transaction fails, remove the staged archive.
        Effect.tapError(() =>
          r2.delete(archiveKey).pipe(Effect.catch(() => Effect.void)),
        ),
      );

    return { jobId: job.id, organizationId };
  }).pipe(
    // Validation code throws tagged errors for readability; turn only those
    // into typed failures so the HTTP layer can map them to 400/409.
    Effect.catchDefect((defect) =>
      defect instanceof TenantCutoverError ? Effect.fail(defect) : Effect.die(defect),
    ),
  );

export const runTenantCutoverExportJob = (
  db: EnterpriseDb,
  job: TenantJobRow,
  now: Date,
  authSecret: string | undefined,
): Effect.Effect<
  {
    artifactKey: string;
    filename: string;
    bytes: number;
    counts: unknown;
    version: number;
    sections: ReadonlyArray<string>;
  },
  unknown,
  R2
> =>
  Effect.gen(function* () {
    if (!authSecret) throw new Error("AUTH_SECRET is required to open the archive passphrase");

    const organization = yield* db.query.organization.findFirst({
      where: { id: job.organizationId },
    });

    if (!organization) throw new Error("Tenant not found");

    const input = (job.input ?? {}) as CutoverJobInput;
    const passphrase = yield* Effect.tryPromise({
      try: () => openSecret(authSecret, input.passphraseSealed ?? ""),
      catch: () => new Error("Could not open the archive passphrase"),
    });

    yield* db
      .update(schema.tenantJob)
      .set({
        progress: { phase: "building", processed: 0, total: 1, updatedAt: now.toISOString() },
        updatedAt: now,
      })
      .where(eq(schema.tenantJob.id, job.id));

    const built = yield* withTenantJobHeartbeat(
      db,
      job,
      buildTenantCutover(db, organization, {
        passphrase,
        ...(input.sections === undefined ? {} : { sections: input.sections }),
        origin: input.origin ?? "",
        deploymentId: input.deploymentId ?? "",
        authSecret,
        now,
      }),
    );

    const r2 = yield* R2;
    const artifactKey = `jobs/${organization.id}/${job.id}/archive.json`;
    const bytes = new TextEncoder().encode(built.body).byteLength;

    yield* r2.put(artifactKey, built.body, {
      httpMetadata: {
        contentType: "application/json; charset=utf-8",
        cacheControl: "private, no-store",
      },
    });

    return {
      artifactKey,
      filename: built.filename,
      bytes,
      counts: built.counts,
      version: built.version,
      sections: built.sections,
    };
  });

const configBundleFor = (
  payload: CutoverPayload,
  escrowFingerprint: string | null,
): Effect.Effect<ParsedBundle, unknown> =>
  Effect.gen(function* () {
    if (!payload.configuration) throw new Error("The archive has no configuration section.");

    return yield* parseTenantRestoreBundle(JSON.stringify(payload.configuration), {
      escrowCertificateFingerprintSha256: escrowFingerprint,
    });
  });

const existingEscrowFingerprint = (
  db: EnterpriseDb,
  organizationId: string,
): Effect.Effect<string | null, unknown> =>
  Effect.gen(function* () {
    const rows = yield* db
      .select({ value: schema.appleFdeEscrowKey.certificateFingerprintSha256 })
      .from(schema.appleFdeEscrowKey)
      .where(eq(schema.appleFdeEscrowKey.organizationId, organizationId))
      .limit(1);

    return rows[0]?.value ?? null;
  });

const deviceIdFor = (seed: string, key: string) =>
  restoreScopedId("dv_", seed, `device:${key}`);

export const runTenantCutoverImportJob = (
  db: EnterpriseDb,
  job: TenantJobRow,
  now: Date,
  authSecret: string | undefined,
): Effect.Effect<CutoverImportResponse, unknown, R2> =>
  Effect.gen(function* () {
    if (!authSecret) throw new Error("AUTH_SECRET is required to open the archive passphrase");

    const organization = yield* db.query.organization.findFirst({
      where: { id: job.organizationId },
    });

    if (!organization) throw new Error("Tenant not found");

    const input = (job.input ?? {}) as CutoverJobInput;
    const r2 = yield* R2;

    const passphrase = yield* Effect.tryPromise({
      try: () => openSecret(authSecret, input.passphraseSealed ?? ""),
      catch: () => new Error("Could not open the archive passphrase"),
    });

    const archiveObject = yield* r2.get(input.archiveKey ?? "");
    const archive = yield* Effect.tryPromise(() => archiveObject.text());
    const decoded = yield* decodeCutover(archive, passphrase);
    const payload = decoded.payload;

    const escrowFingerprint = yield* existingEscrowFingerprint(db, organization.id);
    const bundle = yield* configBundleFor(
      payload,
      payload.escrowKey
        ? input.replaceEscrowKey || !escrowFingerprint
          ? payload.escrowKey.certificateFingerprintSha256
          : escrowFingerprint
        : escrowFingerprint,
    );

    const seed = job.id;
    const ids = restoreIdsFor(bundle, seed);
    const stored = job.cursor?.state?.cutover as CutoverJobState | undefined;
    let current: CutoverJobState = stored ?? initialCutoverState();

    const commit = (database: EnterpriseDb | TenantRestoreTransaction, next: CutoverJobState) =>
      Effect.gen(function* () {
        const total =
          (payload.devices?.length ?? 0) +
          bundle.policies.length +
          bundle.groups.length +
          bundle.applications.length +
          (payload.members?.length ?? 0) +
          (payload.audit?.length ?? 0) +
          5;

        yield* updateTenantJobStep(
          database,
          job,
          {
            phase: next.phase,
            offset: next.offset,
            parts: 0,
            bytes: 0,
            state: { cutover: next },
          },
          { phase: next.phase, processed: next.offset, total },
          now,
        );
      });

    while (current.phase !== "done") {
      const previous = current;

      current = yield* db.transaction((tx) =>
        Effect.gen(function* () {
          // Shadow the outer handle so every write and the checkpoint commit
          // in this chunk's transaction. A crash rolls both back together.
          const db = tx;
          let current: CutoverJobState = previous;

      if (current.phase === "devices") {
        const devices = payload.devices ?? [];
        const slice = devices.slice(current.offset, current.offset + CUTOVER_CHUNK);
        const target = yield* loadExistingState(db, organization.id);
        const serials = new Map(
          target.devices.flatMap((device) =>
            device.serial ? [[device.serial.toLowerCase(), device] as const] : [],
          ),
        );
        let imported = 0;
        let skipped = 0;
        let secretsImported = 0;
        let secretsSkipped = 0;

        for (const device of slice) {
          const serial = device.serial?.trim() || null;
          const bySerial = serial ? serials.get(serial.toLowerCase()) : undefined;

          if (bySerial && bySerial.id !== device.key) {
            if (input.deviceConflicts !== "skip")
              throw new Error(
                `Device serial "${serial}" already exists in the target tenant.`,
              );

            skipped++;
            continue;
          }

          let deviceId = bySerial?.id ?? deviceIdFor(seed, device.key);
          const taken = target.devices.find((row) => row.id === deviceId);
          if (!bySerial && taken && taken.serial !== serial) deviceId = DeviceId.make();

          const status = device.platform === "android" ? "unenrolled" : device.status;

          if (bySerial || target.devices.some((row) => row.id === deviceId))
            yield* db
              .update(schema.device)
              .set({
                name: device.name,
                serial,
                proto: device.platform,
                status,
                model: device.model ?? null,
                vendor: device.vendor ?? null,
                osVersion: device.osVersion ?? null,
                osBuild: device.osBuild ?? null,
                osEdition: device.osEdition ?? null,
                physicalName: device.physicalName ?? null,
                physicalNameAt: device.physicalNameAt ? new Date(device.physicalNameAt) : null,
                namePushEnabled: device.namePushEnabled ?? null,
                appliedName: device.appliedName ?? null,
                appliedNameAt: device.appliedNameAt ? new Date(device.appliedNameAt) : null,
                lockScreenMessage: device.lockScreenMessage ?? null,
                lockScreenIncludeAssetTag: device.lockScreenIncludeAssetTag ?? null,
                appliedLockScreenMessage: device.appliedLockScreenMessage ?? null,
                appliedLockScreenAssetTag: device.appliedLockScreenAssetTag ?? null,
                appliedLockScreenName: device.appliedLockScreenName ?? null,
                appliedLockScreenAt: device.appliedLockScreenAt
                  ? new Date(device.appliedLockScreenAt)
                  : null,
                assetTag: device.assetTag ?? null,
                notes: device.notes ?? null,
                enrolledAt: new Date(device.enrolledAt),
                lastSeenAt: new Date(device.lastSeenAt),
                dmIdentifier: device.dmIdentifier ?? null,
                dmCertHash: device.dmCertHash ?? null,
                dmIdentityFingerprint: device.dmIdentityFingerprint ?? null,
              })
              .where(eq(schema.device.id, deviceId));
          else
            yield* db.insert(schema.device).values({
              id: deviceId,
              organizationId: organization.id,
              proto: device.platform,
              status,
              name: device.name,
              serial,
              model: device.model ?? null,
              vendor: device.vendor ?? null,
              osVersion: device.osVersion ?? null,
              osBuild: device.osBuild ?? null,
              osEdition: device.osEdition ?? null,
              physicalName: device.physicalName ?? null,
              physicalNameAt: device.physicalNameAt ? new Date(device.physicalNameAt) : null,
              namePushEnabled: device.namePushEnabled ?? null,
              appliedName: device.appliedName ?? null,
              appliedNameAt: device.appliedNameAt ? new Date(device.appliedNameAt) : null,
              lockScreenMessage: device.lockScreenMessage ?? null,
              lockScreenIncludeAssetTag: device.lockScreenIncludeAssetTag ?? null,
              appliedLockScreenMessage: device.appliedLockScreenMessage ?? null,
              appliedLockScreenAssetTag: device.appliedLockScreenAssetTag ?? null,
              appliedLockScreenName: device.appliedLockScreenName ?? null,
              appliedLockScreenAt: device.appliedLockScreenAt
                ? new Date(device.appliedLockScreenAt)
                : null,
              assetTag: device.assetTag ?? null,
              notes: device.notes ?? null,
              enrolledAt: new Date(device.enrolledAt),
              lastSeenAt: new Date(device.lastSeenAt),
              dmIdentifier: device.dmIdentifier ?? null,
              dmCertHash: device.dmCertHash ?? null,
              dmIdentityFingerprint: device.dmIdentityFingerprint ?? null,
            });

          if (device.apple)
            yield* db
              .insert(schema.deviceApple)
              .values({
                deviceId,
                enrollmentId: device.apple.enrollmentId ?? null,
                enrollmentMode: device.apple.enrollmentMode ?? null,
                token: device.apple.token ?? null,
                pushMagic: device.apple.pushMagic ?? null,
                topic: device.apple.topic ?? null,
                unlockToken: device.apple.unlockToken ?? null,
                bootstrapToken: device.apple.bootstrapToken ?? null,
                bootstrapTokenEscrowed: device.apple.bootstrapTokenEscrowed ?? null,
                awaitingConfiguration: device.apple.awaitingConfiguration ?? false,
                configured: device.apple.configured ?? true,
                declarationMode: device.apple.declarationMode ?? null,
                tokenUpdatedAt: now,
              })
              .onDuplicateKeyUpdate({
                set: {
                  token: device.apple.token ?? null,
                  pushMagic: device.apple.pushMagic ?? null,
                  topic: device.apple.topic ?? null,
                  tokenUpdatedAt: now,
                },
              });

          for (const secret of device.secrets ?? []) {
            const sealed = yield* Effect.tryPromise({
              try: () => sealSecret(authSecret, secret.value),
              catch: () => null,
            });

            if (sealed === null) {
              secretsSkipped++;
              continue;
            }

            yield* db
              .insert(schema.deviceSecret)
              .values({
                deviceId,
                organizationId: organization.id,
                kind: secret.kind,
                sealedValue: sealed,
                format: secret.format,
                createdAt: now,
                updatedAt: now,
                rotatedAt: null,
              })
              .onDuplicateKeyUpdate({
                set: { sealedValue: sealed, format: secret.format, updatedAt: now },
              });

            secretsImported++;
          }

          imported++;
        }

        current = {
          ...current,
          offset: current.offset + slice.length,
          counts: {
            ...current.counts,
            devices: current.counts.devices + imported,
            deviceSecrets: current.counts.deviceSecrets + secretsImported,
          },
          skipped: {
            ...current.skipped,
            devices: current.skipped.devices + skipped,
            deviceSecrets: current.skipped.deviceSecrets + secretsSkipped,
          },
        };

        if (current.offset >= devices.length) {
          current = nextPhase(current, "config");
          current = { ...current, configCursor: current.configCursor ?? initialRestoreCursor() };
        }
      } else if (current.phase === "config") {
        const actor = {
          accountId: job.requestedByAccountId ?? "system",
          email: "",
        };
        const cursor = current.configCursor ?? initialRestoreCursor();
        const step = yield* runRestoreStep(db, {
          organization,
          bundle,
          actor,
          timestamp: now,
          seed,
        }, cursor);

        current = {
          ...current,
          offset: step.cursor.offset,
          configCursor: step.cursor,
        };

        if (step.done) {
          const applied = restoreApplied(bundle, step.cursor, seed);

          current = {
            ...nextPhase(current, "deviceMemberships"),
            counts: {
              ...current.counts,
              groups: applied.counts.groups,
              policies: applied.counts.policies,
              applications: applied.counts.applications,
              preRegistrations: applied.counts.preRegistrations,
              groupMemberships: applied.counts.devices,
            },
            skipped: {
              ...current.skipped,
              devices: current.skipped.devices + applied.skippedDevices,
            },
            applicationsWithoutFiles: applied.applicationsWithoutFiles,
          };
        }
      } else if (current.phase === "deviceMemberships") {
        const devices = payload.devices ?? [];
        const slice = devices.slice(current.offset, current.offset + CUTOVER_CHUNK);
        const target = yield* loadExistingState(db, organization.id);
        const serials = new Map(
          target.devices.flatMap((device) =>
            device.serial ? [[device.serial.toLowerCase(), device.id] as const] : [],
          ),
        );
        const groupDeviceValues: Array<{
          groupId: string;
          deviceId: string;
          source: "manual";
        }> = [];
        const devicePolicyValues: Array<{
          deviceId: string;
          policyId: string;
          mode: "include" | "exclude";
        }> = [];
        const applicationDeviceValues: Array<{ deviceId: string; applicationId: string }> = [];

        for (const device of slice) {
          const serial = device.serial?.trim() || null;
          const deviceId =
            (serial ? serials.get(serial.toLowerCase()) : undefined) ?? deviceIdFor(seed, device.key);
          const actual = target.devices.find((row) => row.id === deviceId)?.id;

          if (!actual) continue;

          for (const groupKey of device.groupKeys ?? []) {
            const groupId = ids.groups.get(groupKey);
            if (groupId) groupDeviceValues.push({ groupId, deviceId: actual, source: "manual" });
          }

          for (const policyKey of device.policyKeys ?? []) {
            const policyId = ids.policies.get(policyKey);
            if (policyId)
              devicePolicyValues.push({ deviceId: actual, policyId, mode: "include" });
          }

          for (const policyKey of device.excludedPolicyKeys ?? []) {
            const policyId = ids.policies.get(policyKey);
            if (policyId)
              devicePolicyValues.push({ deviceId: actual, policyId, mode: "exclude" });
          }

          for (const applicationKey of device.applicationKeys ?? []) {
            const applicationId = ids.applications.get(applicationKey);
            if (applicationId)
              applicationDeviceValues.push({ deviceId: actual, applicationId });
          }
        }

        if (groupDeviceValues.length > 0)
          yield* db.insert(schema.groupDevice).ignore().values(groupDeviceValues);
        if (devicePolicyValues.length > 0)
          yield* db.insert(schema.devicePolicy).ignore().values(devicePolicyValues);
        if (applicationDeviceValues.length > 0)
          yield* db.insert(schema.applicationDevice).ignore().values(applicationDeviceValues);

        current = {
          ...current,
          offset: current.offset + slice.length,
          counts: {
            ...current.counts,
            groupMemberships: current.counts.groupMemberships + groupDeviceValues.length,
          },
        };

        if (current.offset >= devices.length) current = nextPhase(current, "scep");
      } else if (current.phase === "scep") {
        let scepImported = current.counts.scepCa;
        let escrowImported = current.counts.escrowKey;

        // The CA, trust anchors and escrow key are single rows; certificates
        // are chunked below so identity history cannot hold one transaction.
        if (current.offset === 0) {
          const [existingCa] = yield* db
            .select()
            .from(schema.scepCa)
            .where(eq(schema.scepCa.organizationId, organization.id))
            .limit(1);

          if (payload.scepCa) {
            const sourceDescription = yield* describeScepCa(payload.scepCa.certPem).pipe(
              Effect.catch(() => Effect.succeed(null)),
            );
            const ca = payload.scepCa;
            const caMaterial = ca.privateKeyPem
              ? yield* importScepCa({
                  certificatePem: ca.certPem,
                  privateKeyPem: ca.privateKeyPem,
                }).pipe(Effect.catch(() => Effect.succeed(null)))
              : null;
            const sameAsExisting =
              existingCa != null && sourceDescription != null && existingCa.certPem === ca.certPem;

            if (caMaterial) {
              const sealed = yield* Effect.tryPromise({
                try: () => sealCaPrivateKey(authSecret, caMaterial.privateKeyJwk),
                catch: () => null,
              });

              if (sealed) {
                const updated = yield* db
                  .update(schema.scepCa)
                  .set({
                    certPem: caMaterial.certPem,
                    privateKeyJwk: sealed,
                    source: caMaterial.source,
                    rotatedAt: existingCa ? now : null,
                  })
                  .where(eq(schema.scepCa.organizationId, organization.id));

                if (updated.affectedRows === 0)
                  yield* db.insert(schema.scepCa).values({
                    organizationId: organization.id,
                    certPem: caMaterial.certPem,
                    privateKeyJwk: sealed,
                    source: caMaterial.source,
                    createdAt: now,
                    rotatedAt: null,
                  });

                scepImported = true;
              }
            }

            if (!scepImported && sourceDescription && existingCa && !sameAsExisting)
              yield* db
                .insert(schema.scepCaTrust)
                .ignore()
                .values({
                  id: ScepCaId.make(),
                  organizationId: organization.id,
                  certPem: ca.certPem,
                  fingerprintSha256: sourceDescription.fingerprintSha256,
                  source: ca.source,
                  retiredAt: now,
                  trustUntil: sourceDescription.notAfter,
                  createdAt: now,
                });
          }

          for (const anchor of payload.scepTrustAnchors ?? [])
            yield* db
              .insert(schema.scepCaTrust)
              .ignore()
              .values({
                id: ScepCaId.make(),
                organizationId: organization.id,
                certPem: anchor.certPem,
                fingerprintSha256: anchor.fingerprintSha256,
                source: anchor.source,
                retiredAt: new Date(anchor.retiredAt),
                trustUntil: new Date(anchor.trustUntil),
                createdAt: new Date(anchor.createdAt),
              });

          if (payload.escrowKey) {
            const sealedPrivateKey = yield* Effect.tryPromise({
              try: () => sealSecret(authSecret, payload.escrowKey!.privateKeyPem),
              catch: () => null,
            });

            if (sealedPrivateKey) {
              yield* db
                .insert(schema.appleFdeEscrowKey)
                .values({
                  organizationId: organization.id,
                  certificatePem: payload.escrowKey.certificatePem,
                  sealedPrivateKey,
                  certificateFingerprintSha256: payload.escrowKey.certificateFingerprintSha256,
                  subject: payload.escrowKey.subject ?? null,
                  certificateNotAfter: payload.escrowKey.certificateNotAfter
                    ? new Date(payload.escrowKey.certificateNotAfter)
                    : null,
                  source: payload.escrowKey.source,
                  createdAt: new Date(payload.escrowKey.createdAt),
                  updatedAt: now,
                })
                .onDuplicateKeyUpdate({
                  set: {
                    certificatePem: payload.escrowKey.certificatePem,
                    sealedPrivateKey,
                    certificateFingerprintSha256: payload.escrowKey.certificateFingerprintSha256,
                    updatedAt: now,
                  },
                });
              escrowImported = true;
            }
          }
        }

        const certificates = payload.scepCertificates ?? [];
        const slice = certificates.slice(current.offset, current.offset + CUTOVER_CHUNK);
        const target = yield* loadExistingState(db, organization.id);
        const targetDeviceIds = new Set(target.devices.map((device) => device.id));
        const serialToId = new Map(
          target.devices.flatMap((device) =>
            device.serial ? [[device.serial.toLowerCase(), device.id] as const] : [],
          ),
        );
        const deviceIdByKey = new Map(
          (payload.devices ?? []).map((device) => [
            device.key,
            (device.serial ? serialToId.get(device.serial.toLowerCase()) : undefined) ??
              deviceIdFor(seed, device.key),
          ]),
        );

        for (const certificate of slice) {
          // A source device key resolves to the serial-matched row when the
          // target already had it, otherwise to the deterministic id the
          // device phase wrote.
          const candidate = certificate.deviceKey
            ? deviceIdByKey.get(certificate.deviceKey)
            : null;
          const deviceId = candidate && targetDeviceIds.has(candidate) ? candidate : null;

          yield* db
            .insert(schema.scepIssuedCertificate)
            .ignore()
            .values({
              serial: certificate.serial,
              organizationId: organization.id,
              enrollmentId: organization.id,
              deviceId,
              caFingerprintSha256: certificate.caFingerprintSha256 ?? null,
              notAfter: new Date(certificate.notAfter),
              revokedAt: certificate.revokedAt ? new Date(certificate.revokedAt) : null,
              createdAt: new Date(certificate.createdAt),
            });
        }

        current = {
          ...current,
          offset: current.offset + slice.length,
          counts: {
            ...current.counts,
            certificates: current.counts.certificates + slice.length,
            scepCa: scepImported,
            escrowKey: escrowImported,
          },
        };

        if (current.offset >= certificates.length) current = nextPhase(current, "members");
      } else if (current.phase === "members") {
        const members = payload.members ?? [];
        const slice = members.slice(current.offset, current.offset + CUTOVER_CHUNK);
        const emails = [...new Set(slice.map((member) => member.email.toLowerCase()))].filter(Boolean);
        const accounts = emails.length
          ? yield* db
              .select({ id: schema.account.id, email: schema.account.email })
              .from(schema.account)
              .where(inArray(schema.account.email, emails))
          : [];
        const accountByEmail = new Map(
          accounts.map((account) => [account.email.toLowerCase(), account.id]),
        );
        const existingMembers = yield* db
          .select({ accountId: schema.member.accountId })
          .from(schema.member)
          .where(eq(schema.member.organizationId, organization.id));
        const memberAccountIds = new Set(existingMembers.map((member) => member.accountId));
        const roleRows = yield* db
          .select({ id: schema.tenantRole.id, name: schema.tenantRole.name })
          .from(schema.tenantRole)
          .where(eq(schema.tenantRole.organizationId, organization.id));
        const roleIdByName = new Map(roleRows.map((role) => [role.name, role.id]));
        let imported = 0;
        let skipped = 0;
        let invitations = 0;
        const needsReissue: Array<CutoverNeedsReissue> = [];

        for (const member of slice) {
          const email = member.email.toLowerCase();
          const accountId = accountByEmail.get(email);

          if (accountId && memberAccountIds.has(accountId)) {
            skipped++;
            continue;
          }

          const resolved = roleForMember(member, {
            mode: input.mode ?? "new",
            customRoleId: member.customRoleName
              ? (roleIdByName.get(member.customRoleName) ?? null)
              : null,
            needsReissue,
          });

          if (accountId) {
            yield* db.insert(schema.member).values({
              id: MemberId.make(),
              organizationId: organization.id,
              accountId,
              role: resolved.role,
              customRoleId: resolved.customRoleId,
              createdAt: now,
              updatedAt: now,
            });
            memberAccountIds.add(accountId);
            imported++;
            continue;
          }

          yield* db.insert(schema.invitation).values({
            id: InvitationId.make(),
            organizationId: organization.id,
            inviterId: job.requestedByAccountId ?? "",
            email: member.email,
            role: resolved.role,
            customRoleId: resolved.customRoleId,
            status: "pending",
            tokenHash: null,
            expiresAt: new Date(now.getTime() + 14 * 24 * 60 * 60 * 1000),
            lastSentAt: null,
            sendCount: 0,
            acceptedAt: null,
            createdAt: now,
            updatedAt: now,
          });
          invitations++;
        }

        current = {
          ...current,
          offset: current.offset + slice.length,
          counts: {
            ...current.counts,
            members: current.counts.members + imported,
            invitations: current.counts.invitations + invitations,
          },
          skipped: { ...current.skipped, members: current.skipped.members + skipped },
        };

        if (current.offset >= members.length) current = nextPhase(current, "invitations");
      } else if (current.phase === "invitations") {
        const invitations = payload.invitations ?? [];
        const slice = invitations.slice(current.offset, current.offset + CUTOVER_CHUNK);
        let imported = 0;
        let skipped = 0;

        for (const invitation of slice) {
          const [exists] = yield* db
            .select({ id: schema.invitation.id })
            .from(schema.invitation)
            .where(
              and(
                eq(schema.invitation.organizationId, organization.id),
                eq(schema.invitation.email, invitation.email),
              ),
            )
            .limit(1);

          if (exists) {
            skipped++;
            continue;
          }

          yield* db.insert(schema.invitation).values({
            id: InvitationId.make(),
            organizationId: organization.id,
            inviterId: job.requestedByAccountId ?? "",
            email: invitation.email,
            role: invitation.role ?? "member",
            customRoleId: null,
            status: "pending",
            tokenHash: null,
            expiresAt: new Date(invitation.expiresAt),
            lastSentAt: null,
            sendCount: 0,
            acceptedAt: null,
            createdAt: new Date(invitation.createdAt),
            updatedAt: now,
          });
          imported++;
        }

        current = {
          ...current,
          offset: current.offset + slice.length,
          counts: {
            ...current.counts,
            invitations: current.counts.invitations + imported,
          },
          skipped: { ...current.skipped, invitations: current.skipped.invitations + skipped },
        };

        if (current.offset >= invitations.length) current = nextPhase(current, "audit");
      } else if (current.phase === "audit") {
        const entries = payload.audit ?? [];
        const remaining = Math.max(0, CUTOVER_MAX_AUDIT_ROWS - current.counts.auditEntries);
        const slice = entries.slice(
          current.offset,
          Math.min(current.offset + 200, current.offset + remaining),
        );

        for (const entry of slice)
          yield* db.insert(schema.auditLog).values({
            id: AuditId.make(),
            organizationId: organization.id,
            actorAccountId: null,
            actorEmail: entry.actorEmail ?? null,
            actorType: "account",
            category: entry.action.startsWith("account.") ? "account" : "mdm",
            action: entry.action,
            targetType: entry.targetType,
            targetId: entry.targetId ?? null,
            metadata:
              entry.metadata === undefined
                ? null
                : (redactAuditObjectKeys(entry.metadata) as typeof entry.metadata),
            ip: null,
            userAgent: null,
            createdAt: new Date(entry.createdAt),
          });

        current = {
          ...current,
          offset: current.offset + slice.length,
          counts: {
            ...current.counts,
            auditEntries: current.counts.auditEntries + slice.length,
          },
        };

        if (current.offset >= entries.length || current.counts.auditEntries >= CUTOVER_MAX_AUDIT_ROWS) {
          current = nextPhase(current, "finalize");
          current = {
            ...current,
            skipped: {
              ...current.skipped,
              auditEntries:
                current.skipped.auditEntries +
                Math.max(0, entries.length - current.counts.auditEntries),
            },
          };
        }
      } else if (current.phase === "finalize") {
        yield* db.insert(schema.auditLog).values({
          id: AuditId.make(),
          organizationId: organization.id,
          actorAccountId: job.requestedByAccountId,
          actorEmail: null,
          actorType: "account",
          category: "system",
          action: "tenant.cutover_imported",
          targetType: "tenant",
          targetId: organization.id,
          metadata: {
            jobId: job.id,
            sourceTenantId: payload.source.tenantId,
            sourceSlug: payload.source.slug,
            sourceOrigin: payload.source.origin,
            sourceDeploymentId: payload.source.deploymentId,
            mode: input.mode ?? "new",
            counts: current.counts,
          },
          ip: null,
          userAgent: null,
          createdAt: now,
        });

        current = nextPhase(current, "done");
      }

      yield* commit(db, current);
          return current;
        }),
      );
    }

    const needsReissue = [...(input.needsReissue ?? [])];

    if (current.applicationsWithoutFiles > 0)
      needsReissue.push({
        kind: "application_files",
        item: `${current.applicationsWithoutFiles} application(s)`,
        reason:
          "Uploaded application files are not part of an archive, or referenced an object outside the target tenant. Re-upload them after import.",
      });

    return {
      tenantId: TenantId.fromParam(organization.id),
      slug: organization.slug,
      mode: input.mode ?? "new",
      source: payload.source,
      imported: {
        ...current.counts,
        scepCa: current.counts.scepCa,
        escrowKey: current.counts.escrowKey,
      },
      skipped: {
        ...current.skipped,
        auditEntries:
          current.skipped.auditEntries +
          (payload.auditTruncated ? CUTOVER_MAX_AUDIT_ROWS : 0),
      },
      conflicts: [],
      needsReissue,
      warnings: [],
    };
  });
