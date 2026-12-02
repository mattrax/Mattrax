import { DeviceId, ExecutionId, ScriptId } from "@mattrax/crypto";
import { Effect, Option, Predicate, Schema } from "effect";
import { and, asc, desc, eq, inArray, like, lt } from "drizzle-orm";
import { schema as s } from "@mattrax/enterprise-core";
import {
  SCRIPT_ACTIVE_STATUSES,
  SCRIPT_EXECUTION_LIST_DEFAULT,
  SCRIPT_EXECUTION_LIST_MAX,
  SCRIPT_EXECUTION_RETENTION_DAYS,
  SCRIPT_RUN_EXPIRY_MS,
  SCRIPT_TERMINAL_STATUSES,
  ScriptEnvironmentEntry,
  ScriptExecutionStatus,
  ScriptLanguage,
  ScriptRunAs,
  ScriptTriggerType,
  capScriptOutput,
  manualRunDedupeSource,
  normalizeScriptTrigger,
  parseScriptConfigurationKind,
  resolveAssignedScriptIds,
  scriptConfigurationKind,
  scriptPolicySystemKey,
  scriptExecutionIsExpired,
  scriptProblem,
  scriptSecretValues,
  updatedAtSatisfiesPrecondition,
} from "@mattrax/enterprise-domain";
import type {
  UpdatedAtPrecondition,
  CreateScriptRequest,
  PatchScriptAssignmentsRequest,
  PatchScriptRequest,
  RunScriptTarget,
  ScriptAgentResultRequest,
  ScriptAgentScript,
  ScriptExecutionInfo,
  ScriptInfo,
  ScriptSettings,
} from "@mattrax/enterprise-domain";
import {
  loadTenantPolicyResolutionInputs,
  resolveEffectivePolicy,
  resolveEffectivePolicyForDevice,
} from "@mattrax/mdm-core";
import type { EnterpriseDb } from "../schema.ts";
import { collectScriptAttributeValues } from "./attributes.ts";
import {
  SCRIPT_COMPILER_VERSION,
  compileScriptBody,
  scriptLanguageNeedsCompilation,
} from "@mattrax/enterprise-domain/scriptCompiler";

/**
 * Script persistence and execution queue.
 *
 * The HTTP handlers own RBAC, step-up and audit context; this module owns the
 * tenant-scoped queries, the per-device queue and result ingestion. Every
 * query filters by `organization_id` because it is also the tenant boundary
 * for the agent result endpoint, which has no session.
 */

const day = 24 * 60 * 60 * 1000;

export const SCRIPT_EXECUTION_SWEEP_LIMIT = 5_000;

const hex = (bytes: Uint8Array) =>
  Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");

export const sha256Hex = async (value: string): Promise<string> =>
  hex(new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(value))));

const sha256Effect = (value: string) => Effect.promise(() => sha256Hex(value));

/**
 * Digest of everything a device runs; a change re-runs `install` triggers.
 *
 * For TypeScript this hashes the source, not the compiled output: an operator
 * sees the revision they edited, and a change to the compiler itself does not
 * make every device re-run an install trigger. The profile is still replaced
 * when the compiled body changes, because it is part of the profile bytes.
 */
export const scriptDigest = async (script: {
  readonly id: string;
  readonly language: string;
  readonly body: string;
  readonly runAs: string;
  readonly timeoutSeconds: number;
  readonly environment: ReadonlyArray<ScriptEnvironmentEntry> | null;
  readonly triggerType: string;
  readonly intervalSeconds: number | null;
  readonly cronExpression: string | null;
}): Promise<string> =>
  {
    const fields: unknown[] = [
      script.id,
      script.language,
      script.body,
      script.runAs,
      script.timeoutSeconds,
      script.environment ?? [],
      script.triggerType,
      script.intervalSeconds,
      script.cronExpression,
    ];

    // Keep shell digests byte-identical to 1.0; a compiler fix only needs to
    // invalidate the scripts whose compiled output can change.
    if (script.language === "typescript") fields.push(`compiler:${SCRIPT_COMPILER_VERSION}`);

    return sha256Hex(JSON.stringify(fields));
  };

const iso = (value: Date | null | undefined) => (value ? value.toISOString() : null);

type ScriptRow = typeof s.script.$inferSelect;

type DeviceRow = typeof s.device.$inferSelect;

type ExecutionRow = typeof s.scriptExecution.$inferSelect;

const environmentOf = (row: ScriptRow): ReadonlyArray<ScriptEnvironmentEntry> => {
  const decoded = Schema.decodeUnknownOption(Schema.NullOr(Schema.Array(ScriptEnvironmentEntry)))(
    row.environment,
  );

  return Option.match(decoded, {
    onNone: () => [],
    onSome: (value) => value ?? [],
  });
};

const triggerOf = (row: ScriptRow) => ({
  type: Schema.decodeUnknownSync(ScriptTriggerType)(row.triggerType),
  intervalSeconds: row.intervalSeconds,
  cronExpression: row.cronExpression,
});

const toScriptInfo = (
  row: ScriptRow,
  counts: {
    readonly deviceCount: number;
    readonly groupCount: number;
    readonly assignedDeviceCount: number;
    readonly lastRunAt: Date | null;
    readonly lastRunStatus: string | null;
  },
): ScriptInfo => ({
  id: ScriptId.fromParam(row.id),
  name: row.name,
  description: row.description,
  language: row.language,
  runAs: row.runAs,
  timeoutSeconds: row.timeoutSeconds,
  environment: [...environmentOf(row)],
  trigger: triggerOf(row),
  enabled: row.enabled,
  deviceCount: counts.deviceCount,
  groupCount: counts.groupCount,
  assignedDeviceCount: counts.assignedDeviceCount,
  lastRunAt: iso(counts.lastRunAt),
  lastRunStatus: Option.getOrNull(
    Schema.decodeUnknownOption(ScriptExecutionStatus)(counts.lastRunStatus),
  ),
  createdAt: row.createdAt.toISOString(),
  updatedAt: row.updatedAt.toISOString(),
});

const scriptById = (db: EnterpriseDb, organizationId: string, scriptId: string) =>
  db.query.script.findFirst({ where: { id: scriptId, organizationId } });

/**
 * Device ids each script reaches through policy configuration kinds.
 *
 * Script delivery is a policy configuration, so the assignment shim is not the
 * only source. The tenant graph is loaded once and resolved in memory, which
 * keeps the per-script lookups from issuing a query set per device.
 */
const policyScriptDeviceIds = (db: EnterpriseDb, organizationId: string) =>
  Effect.gen(function* () {
    const [anyPolicyScript] = yield* db
      .select({ kind: s.configuration.kind })
      .from(s.configuration)
      .innerJoin(s.policy, eq(s.policy.id, s.configuration.policyId))
      .where(
        and(
          eq(s.policy.organizationId, organizationId),
          like(s.configuration.kind, "mttx.apple.script.%"),
        ),
      )
      .limit(1);

    // Most tenants have no script policy; skip the fleet resolution entirely.
    if (!anyPolicyScript) return new Map<string, Set<string>>();

    const inputs = yield* loadTenantPolicyResolutionInputs(db, organizationId);
    const byScript = new Map<string, Set<string>>();

    for (const device of inputs.devices) {
      const input = inputs.inputFor(device.id);

      if (!input) continue;

      const effective = resolveEffectivePolicy({ ...input, channel: "device" });

      for (const configuration of effective.configurations) {
        const scriptId = parseScriptConfigurationKind(configuration.kind);

        if (!scriptId) continue;
        const devices = byScript.get(scriptId) ?? new Set<string>();

        devices.add(device.id);
        byScript.set(scriptId, devices);
      }
    }

    return byScript;
  });

/** Every device that receives any script, for the tenant kill switch. */
export const scriptDeliveryDeviceIdsForTenant = (
  db: EnterpriseDb,
  organizationId: string,
) =>
  Effect.gen(function* () {
    const policyDevices = yield* policyScriptDeviceIds(db, organizationId);
    const ids = new Set<string>();

    for (const devices of policyDevices.values()) for (const id of devices) ids.add(id);

    const assignments = yield* db
      .select({
        targetType: s.scriptAssignment.targetType,
        targetId: s.scriptAssignment.targetId,
      })
      .from(s.scriptAssignment)
      .where(eq(s.scriptAssignment.organizationId, organizationId));

    for (const row of assignments)
      if (row.targetType === "device") ids.add(row.targetId);

    const groupIds = assignments
      .filter((row) => row.targetType === "group")
      .map((row) => row.targetId);

    if (groupIds.length > 0)
      for (const row of yield* db
        .select({ deviceId: s.groupDevice.deviceId })
        .from(s.groupDevice)
        .where(inArray(s.groupDevice.groupId, groupIds)))
        ids.add(row.deviceId);

    return [...ids];
  });

/** Device ids a script resolves to, unioning policy delivery and the shim. */
export const scriptAssignedDeviceIds = (
  db: EnterpriseDb,
  organizationId: string,
  scriptId: string,
) =>
  Effect.gen(function* () {
    const assignments = yield* db
      .select({
        targetType: s.scriptAssignment.targetType,
        targetId: s.scriptAssignment.targetId,
      })
      .from(s.scriptAssignment)
      .where(
        and(
          eq(s.scriptAssignment.organizationId, organizationId),
          eq(s.scriptAssignment.scriptId, scriptId),
        ),
      );

    const groupIds = assignments
      .filter((row) => row.targetType === "group")
      .map((row) => row.targetId);

    const directIds = assignments
      .filter((row) => row.targetType === "device")
      .map((row) => row.targetId);

    const memberIds =
      groupIds.length > 0
        ? (yield* db
            .select({ deviceId: s.groupDevice.deviceId })
            .from(s.groupDevice)
            .where(inArray(s.groupDevice.groupId, groupIds))).map((row) => row.deviceId)
        : [];

    const policyDevices = yield* policyScriptDeviceIds(db, organizationId);
    const ids = [
      ...new Set([...directIds, ...memberIds, ...(policyDevices.get(scriptId) ?? [])]),
    ];

    if (ids.length === 0) return [];

    return yield* db
      .select()
      .from(s.device)
      .where(and(eq(s.device.organizationId, organizationId), inArray(s.device.id, ids)));
  });

/**
 * Whether one device currently resolves to a script through an assignment.
 *
 * Result ingestion uses this to keep a device token from inventing a run for a
 * script the device was never given. Group membership is read per device (a
 * group assignment matches when the device is a member), so the check does not
 * scan the fleet.
 */
export const scriptAssignedToDevice = (
  db: EnterpriseDb,
  organizationId: string,
  deviceId: string,
  scriptId: string,
) =>
  Effect.gen(function* () {
    // Policy delivery is authoritative: a device may have received the script
    // without a script_assignment row (the migration removed them).
    const effective = yield* resolveEffectivePolicyForDevice(db, {
      id: deviceId,
      organizationId,
    });

    if (
      effective.configurations.some(
        (configuration) => parseScriptConfigurationKind(configuration.kind) === scriptId,
      )
    )
      return true;

    const [direct] = yield* db
      .select({ scriptId: s.scriptAssignment.scriptId })
      .from(s.scriptAssignment)
      .where(
        and(
          eq(s.scriptAssignment.organizationId, organizationId),
          eq(s.scriptAssignment.scriptId, scriptId),
          eq(s.scriptAssignment.targetType, "device"),
          eq(s.scriptAssignment.targetId, deviceId),
        ),
      )
      .limit(1);

    if (direct) return true;

    const groups = yield* db
      .select({ groupId: s.groupDevice.groupId })
      .from(s.groupDevice)
      .where(eq(s.groupDevice.deviceId, deviceId));

    if (groups.length === 0) return false;

    const [grouped] = yield* db
      .select({ scriptId: s.scriptAssignment.scriptId })
      .from(s.scriptAssignment)
      .where(
        and(
          eq(s.scriptAssignment.organizationId, organizationId),
          eq(s.scriptAssignment.scriptId, scriptId),
          eq(s.scriptAssignment.targetType, "group"),
          inArray(
            s.scriptAssignment.targetId,
            groups.map((group) => group.groupId),
          ),
        ),
      )
      .limit(1);

    return Boolean(grouped);
  });

/** Counts and last-run summary for a page of scripts without N+1 queries. */
const scriptSummaries = (
  db: EnterpriseDb,
  organizationId: string,
  rows: ReadonlyArray<ScriptRow>,
) =>
  Effect.gen(function* () {
    if (rows.length === 0) return [];

    const scriptIds = rows.map((row) => row.id);

    const policyDevices = yield* policyScriptDeviceIds(db, organizationId);

    const assignments = yield* db
      .select()
      .from(s.scriptAssignment)
      .where(
        and(
          eq(s.scriptAssignment.organizationId, organizationId),
          inArray(s.scriptAssignment.scriptId, scriptIds),
        ),
      );

    const groupIds = [
      ...new Set(
        assignments.filter((row) => row.targetType === "group").map((row) => row.targetId),
      ),
    ];

    const members =
      groupIds.length > 0
        ? yield* db
            .select({ groupId: s.groupDevice.groupId, deviceId: s.groupDevice.deviceId })
            .from(s.groupDevice)
            .where(inArray(s.groupDevice.groupId, groupIds))
        : [];

    const devices = yield* db
      .select({ id: s.device.id })
      .from(s.device)
      .where(eq(s.device.organizationId, organizationId));

    const tenantDeviceIds = new Set(devices.map((row) => row.id));

    // One bounded lookup per script. The previous tenant-wide 1,000-row
    // window made an old script look "never run" once a busy script had more.
    const lastRuns = yield* Effect.forEach(
      scriptIds,
      (scriptId) =>
        Effect.gen(function* () {
          return yield* db
            .select({
              status: s.scriptExecution.status,
              createdAt: s.scriptExecution.createdAt,
            })
            .from(s.scriptExecution)
            .where(
              and(
                eq(s.scriptExecution.organizationId, organizationId),
                eq(s.scriptExecution.scriptId, scriptId),
              ),
            )
            .orderBy(desc(s.scriptExecution.createdAt))
            .limit(1);
        }),
      { concurrency: 10 },
    );

    const lastRun = new Map<string, { status: string; at: Date }>();

    scriptIds.forEach((scriptId, index) => {
      const run = lastRuns[index]?.[0];

      if (run) lastRun.set(scriptId, { status: run.status, at: run.createdAt });
    });

    return rows.map((row) => {
      const own = assignments.filter((assignment) => assignment.scriptId === row.id);
      const assigned = new Set<string>();

      for (const assignment of own) {
        if (assignment.targetType === "device" && tenantDeviceIds.has(assignment.targetId))
          assigned.add(assignment.targetId);

        if (assignment.targetType === "group")
          for (const member of members)
            if (member.groupId === assignment.targetId && tenantDeviceIds.has(member.deviceId))
              assigned.add(member.deviceId);
      }

      for (const deviceId of policyDevices.get(row.id) ?? []) assigned.add(deviceId);

      const run = lastRun.get(row.id);

      return toScriptInfo(row, {
        deviceCount: own.filter((assignment) => assignment.targetType === "device").length,
        groupCount: own.filter((assignment) => assignment.targetType === "group").length,
        assignedDeviceCount: assigned.size,
        lastRunAt: run?.at ?? null,
        lastRunStatus: run?.status ?? null,
      });
    });
  });

export const listScripts = (
  db: EnterpriseDb,
  organization: { readonly id: string; readonly scriptsEnabled: boolean },
  permissions: ReadonlySet<string> | ReadonlyArray<string>,
) =>
  Effect.gen(function* () {
    const rows = yield* db
      .select()
      .from(s.script)
      .where(eq(s.script.organizationId, organization.id))
      .orderBy(asc(s.script.name))
      .limit(500);

    return {
      scripts: [...(yield* scriptSummaries(db, organization.id, rows))],
      enabled: organization.scriptsEnabled,
      canRun: [...permissions].includes("scripts.write"),
    };
  });

export const getScriptDetail = (db: EnterpriseDb, organizationId: string, scriptId: string) =>
  Effect.gen(function* () {
    const row = yield* scriptById(db, organizationId, scriptId);

    if (!row) return null;

    const [info] = yield* scriptSummaries(db, organizationId, [row]);

    return { script: info, body: row.body };
  });

type ScriptDraftInput = {
  readonly name: string;
  readonly description?: string | null;
  readonly language: string;
  readonly body: string;
  readonly runAs: string;
  readonly timeoutSeconds: number;
  readonly environment?: ReadonlyArray<ScriptEnvironmentEntry> | null;
  readonly trigger: {
    readonly type: ScriptTriggerType;
    readonly intervalSeconds?: number | null;
    readonly cronExpression?: string | null;
  };
  readonly enabled: boolean;
};

/** Normalised insert values, or the operator-facing validation problem. */
const draftValues = (draft: ScriptDraftInput) => {
  const problem = scriptProblem({
    name: draft.name,
    description: draft.description,
    language: draft.language,
    body: draft.body,
    runAs: draft.runAs,
    timeoutSeconds: draft.timeoutSeconds,
    environment: draft.environment,
    trigger: draft.trigger,
  });

  if (problem) return { problem } as const;

  const compiled = scriptLanguageNeedsCompilation(draft.language)
    ? compileScriptBody(draft.body)
    : null;

  if (compiled && !compiled.ok) return { problem: compiled.problem } as const;

  const trigger = normalizeScriptTrigger(draft.trigger);

  return {
    values: {
      name: draft.name.trim(),
      description: draft.description?.trim() || null,
      language: Schema.decodeUnknownSync(ScriptLanguage)(draft.language),
      body: draft.body,
      compiledBody: compiled?.ok ? compiled.code : null,
      runAs: Schema.decodeUnknownSync(ScriptRunAs)(draft.runAs),
      timeoutSeconds: Math.trunc(draft.timeoutSeconds),
      environment: draft.environment ? [...draft.environment] : null,
      triggerType: trigger.type,
      intervalSeconds: trigger.intervalSeconds,
      cronExpression: trigger.cronExpression,
      enabled: draft.enabled,
    },
  } as const;
};

export const createScript = (
  db: EnterpriseDb,
  organizationId: string,
  userId: string,
  input: CreateScriptRequest,
  now: Date,
) =>
  Effect.gen(function* () {
    const built = draftValues({
      ...input,
      trigger: input.trigger,
      enabled: input.enabled ?? true,
    });

    if ("problem" in built) return built;

    const id = ScriptId.make();

    yield* db.insert(s.script).values({
      id,
      organizationId,
      ...built.values,
      createdByAccountId: userId,
      createdAt: now,
      updatedAt: now,
    });

    return { id };
  });

export const updateScript = (
  db: EnterpriseDb,
  organizationId: string,
  scriptId: string,
  input: PatchScriptRequest,
  now: Date,
  precondition: UpdatedAtPrecondition = { _tag: "Missing" },
) =>
  Effect.gen(function* () {
    const existing = yield* scriptById(db, organizationId, scriptId);

    if (!existing) return { notFound: true as const };

    const built = draftValues({
      name: input.name ?? existing.name,
      description: input.description === undefined ? existing.description : input.description,
      language: input.language ?? existing.language,
      body: input.body ?? existing.body,
      runAs: input.runAs ?? existing.runAs,
      timeoutSeconds: input.timeoutSeconds ?? existing.timeoutSeconds,
      environment: input.environment === undefined ? environmentOf(existing) : input.environment,
      trigger: input.trigger ?? triggerOf(existing),
      enabled: input.enabled ?? existing.enabled,
    });

    if ("problem" in built) return built;

    // Lock the row, compare the version, then write. The lock makes the
    // check and the write atomic, and the comparison understands the
    // second-precision `If-Unmodified-Since` fallback without losing it in a
    // SQL equality predicate.
    const outcome = yield* db.transaction((tx) =>
      Effect.gen(function* () {
        const [current] = yield* tx
          .select()
          .from(s.script)
          .where(and(eq(s.script.id, scriptId), eq(s.script.organizationId, organizationId)))
          .limit(1)
          .for("update");

        if (!current) return { notFound: true as const };

        if (!updatedAtSatisfiesPrecondition(current.updatedAt, precondition))
          return { stale: true as const, current };

        yield* tx
          .update(s.script)
          .set({ ...built.values, updatedAt: now })
          .where(and(eq(s.script.id, scriptId), eq(s.script.organizationId, organizationId)));

        return { status: "ok" as const };
      }),
    );

    return outcome;
  });

export const deleteScript = (db: EnterpriseDb, organizationId: string, scriptId: string) =>
  Effect.gen(function* () {
    const existing = yield* scriptById(db, organizationId, scriptId);

    if (!existing) return { deleted: false };

    // Remove the delivery edge before the script row. Migrated scripts have a
    // system policy of their own; an operator-authored policy may also carry
    // the kind, so delete it from every policy in the tenant.
    const [systemPolicy] = yield* db
      .select({ id: s.policy.id })
      .from(s.policy)
      .where(
        and(
          eq(s.policy.organizationId, organizationId),
          eq(s.policy.systemKey, scriptPolicySystemKey(scriptId)),
        ),
      )
      .limit(1);

    const policyIds = yield* db
      .select({ id: s.policy.id })
      .from(s.policy)
      .where(eq(s.policy.organizationId, organizationId));

    if (policyIds.length > 0)
      yield* db
        .delete(s.configuration)
        .where(
          and(
            eq(s.configuration.kind, scriptConfigurationKind(scriptId)),
            inArray(
              s.configuration.policyId,
              policyIds.map((policy) => policy.id),
            ),
          ),
        );

    if (systemPolicy)
      yield* db.delete(s.policy).where(eq(s.policy.id, systemPolicy.id));

    // Assignments and executions cascade with the script row.
    yield* db
      .delete(s.script)
      .where(and(eq(s.script.id, scriptId), eq(s.script.organizationId, organizationId)));

    return { deleted: true };
  });

export const getScriptAssignments = (db: EnterpriseDb, organizationId: string, scriptId: string) =>
  Effect.gen(function* () {
    const script = yield* scriptById(db, organizationId, scriptId);

    if (!script) return null;

    const rows = yield* db
      .select()
      .from(s.scriptAssignment)
      .where(
        and(
          eq(s.scriptAssignment.organizationId, organizationId),
          eq(s.scriptAssignment.scriptId, scriptId),
        ),
      );

    const [systemPolicy] = yield* db
      .select({ id: s.policy.id })
      .from(s.policy)
      .where(
        and(
          eq(s.policy.organizationId, organizationId),
          eq(s.policy.systemKey, scriptPolicySystemKey(scriptId)),
        ),
      )
      .limit(1);
    const policyDeviceRows = systemPolicy
      ? (yield* db
          .select({ deviceId: s.devicePolicy.deviceId, mode: s.devicePolicy.mode })
          .from(s.devicePolicy)
          .where(eq(s.devicePolicy.policyId, systemPolicy.id))).filter(
          (row) => row.mode === "include",
        )
      : [];
    const policyGroupRows = systemPolicy
      ? (yield* db
          .select({ groupId: s.groupPolicy.groupId, mode: s.groupPolicy.mode })
          .from(s.groupPolicy)
          .where(eq(s.groupPolicy.policyId, systemPolicy.id))).filter(
          (row) => row.mode === "include",
        )
      : [];

    const deviceIds = [
      ...new Set([
        ...rows.filter((row) => row.targetType === "device").map((row) => row.targetId),
        ...policyDeviceRows.map((row) => row.deviceId),
      ]),
    ];
    const groupIds = [
      ...new Set([
        ...rows.filter((row) => row.targetType === "group").map((row) => row.targetId),
        ...policyGroupRows.map((row) => row.groupId),
      ]),
    ];

    const devices =
      deviceIds.length > 0
        ? yield* db
            .select({ id: s.device.id, name: s.device.name })
            .from(s.device)
            .where(
              and(eq(s.device.organizationId, organizationId), inArray(s.device.id, deviceIds)),
            )
        : [];

    const groups =
      groupIds.length > 0
        ? yield* db
            .select({ id: s.enterpriseGroup.id, name: s.enterpriseGroup.name })
            .from(s.enterpriseGroup)
            .where(
              and(
                eq(s.enterpriseGroup.organizationId, organizationId),
                inArray(s.enterpriseGroup.id, groupIds),
              ),
            )
        : [];

    return { devices, groups };
  });

export type AssignmentPatchResult =
  | { readonly status: "ok" }
  | { readonly notFound: true }
  | { readonly problem: string };

export const patchScriptAssignments = (
  db: EnterpriseDb,
  organizationId: string,
  scriptId: string,
  input: PatchScriptAssignmentsRequest,
  now: Date,
) =>
  Effect.gen(function* () {
    const script = yield* scriptById(db, organizationId, scriptId);

    if (!script) return { notFound: true as const };

    const deviceIds = [...(input.assign?.devices ?? []), ...(input.unassign?.devices ?? [])];
    const groupIds = [...(input.assign?.groups ?? []), ...(input.unassign?.groups ?? [])];

    if (deviceIds.length > 0) {
      const found = yield* db
        .select({ id: s.device.id })
        .from(s.device)
        .where(and(eq(s.device.organizationId, organizationId), inArray(s.device.id, deviceIds)));

      if (found.length !== new Set(deviceIds).size)
        return { problem: "One or more devices do not belong to this tenant" };
    }

    if (groupIds.length > 0) {
      const found = yield* db
        .select({ id: s.enterpriseGroup.id })
        .from(s.enterpriseGroup)
        .where(
          and(
            eq(s.enterpriseGroup.organizationId, organizationId),
            inArray(s.enterpriseGroup.id, groupIds),
          ),
        );

      if (found.length !== new Set(groupIds).size)
        return { problem: "One or more groups do not belong to this tenant" };
    }

    // A migrated script has its own system policy. Keep the policy edge in
    // step with the compatibility shim so an unassign actually withdraws the
    // delivered kind instead of leaving the migrated edge behind.
    let [scriptPolicy] = yield* db
      .select({ id: s.policy.id })
      .from(s.policy)
      .where(
        and(
          eq(s.policy.organizationId, organizationId),
          eq(s.policy.systemKey, scriptPolicySystemKey(scriptId)),
        ),
      )
      .limit(1);

    const assigning =
      (input.assign?.devices?.length ?? 0) > 0 || (input.assign?.groups?.length ?? 0) > 0;

    // New scripts become policy-native on their first assignment. Existing
    // scripts keep the shim without forcing a write, and a migration-created
    // policy is reused when present.
    if (!scriptPolicy && assigning) {
      const policyId = `pl_script_${scriptId}`;
      const hash = yield* sha256Effect("{}");

      yield* db
        .insert(s.policy)
        .ignore()
        .values({
          id: policyId,
          organizationId,
          name: script.name,
          notes: "Created from a direct script assignment.",
          priority: 0,
          systemKey: scriptPolicySystemKey(scriptId),
          enabled: true,
          createdAt: now,
          updatedAt: now,
        });

      const [created] = yield* db
        .select({ id: s.policy.id })
        .from(s.policy)
        .where(
          and(
            eq(s.policy.organizationId, organizationId),
            eq(s.policy.systemKey, scriptPolicySystemKey(scriptId)),
          ),
        )
        .limit(1);

      if (created) {
        scriptPolicy = created;
        yield* db
          .insert(s.configuration)
          .values({
            policyId: created.id,
            kind: scriptConfigurationKind(scriptId),
            scope: "device",
            data: {},
            hash,
          })
          .onDuplicateKeyUpdate({ set: { data: {}, hash, scope: "device" } });
      }
    }

    if (scriptPolicy && input.assign?.devices?.length)
      yield* db
        .insert(s.devicePolicy)
        .ignore()
        .values(
          input.assign.devices.map((deviceId) => ({
            deviceId,
            policyId: scriptPolicy.id,
            mode: "include" as const,
          })),
        );

    if (scriptPolicy && input.assign?.groups?.length)
      yield* db
        .insert(s.groupPolicy)
        .ignore()
        .values(
          input.assign.groups.map((groupId) => ({
            groupId,
            policyId: scriptPolicy.id,
            mode: "include" as const,
          })),
        );

    if (scriptPolicy && input.unassign?.devices?.length)
      yield* db
        .delete(s.devicePolicy)
        .where(
          and(
            eq(s.devicePolicy.policyId, scriptPolicy.id),
            inArray(s.devicePolicy.deviceId, input.unassign.devices),
          ),
        );

    if (scriptPolicy && input.unassign?.groups?.length)
      yield* db
        .delete(s.groupPolicy)
        .where(
          and(
            eq(s.groupPolicy.policyId, scriptPolicy.id),
            inArray(s.groupPolicy.groupId, input.unassign.groups),
          ),
        );

    if (input.assign?.devices?.length)
      yield* db
        .insert(s.scriptAssignment)
        .ignore()
        .values(
          input.assign.devices.map((targetId) => ({
            scriptId,
            organizationId,
            targetType: "device" as const,
            targetId,
            createdAt: now,
          })),
        );

    if (input.assign?.groups?.length)
      yield* db
        .insert(s.scriptAssignment)
        .ignore()
        .values(
          input.assign.groups.map((targetId) => ({
            scriptId,
            organizationId,
            targetType: "group" as const,
            targetId,
            createdAt: now,
          })),
        );

    if (input.unassign?.devices?.length)
      yield* db
        .delete(s.scriptAssignment)
        .where(
          and(
            eq(s.scriptAssignment.organizationId, organizationId),
            eq(s.scriptAssignment.scriptId, scriptId),
            eq(s.scriptAssignment.targetType, "device"),
            inArray(s.scriptAssignment.targetId, input.unassign.devices),
          ),
        );

    if (input.unassign?.groups?.length)
      yield* db
        .delete(s.scriptAssignment)
        .where(
          and(
            eq(s.scriptAssignment.organizationId, organizationId),
            eq(s.scriptAssignment.scriptId, scriptId),
            eq(s.scriptAssignment.targetType, "group"),
            inArray(s.scriptAssignment.targetId, input.unassign.groups),
          ),
        );

    return { status: "ok" as const };
  });

/**
 * Expire queued runs whose deadline passed. Called before queueing and by
 * maintenance, so a stale row can never block a fresh run through the unique
 * `(device, script, dedupe_key)` index.
 */
export const expireScriptExecutions = (
  db: EnterpriseDb,
  options: {
    readonly now: Date;
    readonly scriptId?: string;
    readonly deviceId?: string;
    /** Expire one sweep across a fan-out target set. */
    readonly deviceIds?: ReadonlyArray<string>;
  },
) =>
  Effect.gen(function* () {
    if (options.deviceIds && options.deviceIds.length === 0) return 0;

    const conditions = [
      inArray(s.scriptExecution.status, [...SCRIPT_ACTIVE_STATUSES]),
      lt(s.scriptExecution.expiresAt, options.now),
    ];

    if (options.scriptId) conditions.push(eq(s.scriptExecution.scriptId, options.scriptId));

    if (options.deviceId) conditions.push(eq(s.scriptExecution.deviceId, options.deviceId));

    if (options.deviceIds)
      conditions.push(inArray(s.scriptExecution.deviceId, [...options.deviceIds]));

    const expired = yield* db
      .select({ id: s.scriptExecution.id })
      .from(s.scriptExecution)
      .where(and(...conditions))
      .limit(SCRIPT_EXECUTION_SWEEP_LIMIT);

    if (expired.length === 0) return 0;

    yield* db
      .update(s.scriptExecution)
      .set({
        status: "expired",
        dedupeKey: null,
        resultDetail: "The device did not collect this run before its deadline.",
        updatedAt: options.now,
      })
      .where(
        inArray(
          s.scriptExecution.id,
          expired.map((row) => row.id),
        ),
      );

    return expired.length;
  });

const manualDedupeKey = (scriptId: string) => sha256Effect(manualRunDedupeSource(scriptId));

/**
 * Queue a manual run on one device. Returns the existing queued execution when
 * one is already waiting, so the unique index and this lookup agree.
 */
export const queueScriptRun = (
  db: EnterpriseDb,
  organizationId: string,
  script: ScriptRow,
  device: DeviceRow,
  userId: string,
  now: Date,
) =>
  Effect.gen(function* () {
    const skip = (reason: string) => ({
      queued: false as const,
      target: {
        executionId: "",
        deviceId: device.id,
        deviceName: device.name,
        skippedReason: reason,
      },
    });

    if (device.status !== "enrolled")
      return skip("The device is not enrolled, so it cannot run a script.");

    if (device.proto === "android")
      return skip(
        "Android Management API has no arbitrary-script command. Android scripts are unsupported.",
      );

    yield* expireScriptExecutions(db, { now, scriptId: script.id, deviceId: device.id });

    const existing = yield* db
      .select({ id: s.scriptExecution.id })
      .from(s.scriptExecution)
      .where(
        and(
          eq(s.scriptExecution.organizationId, organizationId),
          eq(s.scriptExecution.scriptId, script.id),
          eq(s.scriptExecution.deviceId, device.id),
          eq(s.scriptExecution.status, "queued"),
        ),
      )
      .limit(1);

    if (existing.length > 0)
      return {
        queued: true as const,
        target: {
          executionId: existing[0].id,
          deviceId: device.id,
          deviceName: device.name,
          skippedReason: null,
        },
      };

    const executionId = ExecutionId.make();

    yield* db
      .insert(s.scriptExecution)
      .values({
        id: executionId,
        organizationId,
        scriptId: script.id,
        deviceId: device.id,
        triggerType: "manual",
        status: "queued",
        dedupeKey: yield* manualDedupeKey(script.id),
        requestedByAccountId: userId,
        exitCode: null,
        stdout: null,
        stderr: null,
        stdoutTruncated: false,
        stderrTruncated: false,
        durationMs: null,
        resultDetail: null,
        startedAt: null,
        finishedAt: null,
        expiresAt: new Date(now.getTime() + SCRIPT_RUN_EXPIRY_MS),
        createdAt: now,
        updatedAt: now,
      })
      .onDuplicateKeyUpdate({ set: { updatedAt: now } });

    // A concurrent click may have won the insert; return the row that exists so
    // both callers address the same execution.
    const [stored] = yield* db
      .select({ id: s.scriptExecution.id })
      .from(s.scriptExecution)
      .where(
        and(
          eq(s.scriptExecution.organizationId, organizationId),
          eq(s.scriptExecution.scriptId, script.id),
          eq(s.scriptExecution.deviceId, device.id),
          eq(s.scriptExecution.status, "queued"),
        ),
      )
      .orderBy(asc(s.scriptExecution.createdAt))
      .limit(1);

    return {
      queued: true as const,
      target: {
        executionId: stored?.id ?? executionId,
        deviceId: device.id,
        deviceName: device.name,
        skippedReason: null,
      },
    };
  });

/**
 * Resolve run targets and queue one execution per device. Explicit devices and
 * groups narrow the target set; without them every assigned device is used.
 * Devices the script is not assigned to are reported rather than silently run.
 */
export const runScript = (
  db: EnterpriseDb,
  organizationId: string,
  script: ScriptRow,
  input: { readonly devices?: ReadonlyArray<string>; readonly groups?: ReadonlyArray<string> },
  userId: string,
  now: Date,
) =>
  Effect.gen(function* () {
    const assigned = yield* scriptAssignedDeviceIds(db, organizationId, script.id);
    const assignedById = new Map(assigned.map((device) => [device.id, device]));

    let candidates = assigned;

    const explicit = [...(input.devices ?? []), ...(input.groups ?? [])].length > 0;

    if (explicit) {
      const groupMembers =
        input.groups && input.groups.length > 0
          ? yield* db
              .select({ deviceId: s.groupDevice.deviceId })
              .from(s.groupDevice)
              .where(inArray(s.groupDevice.groupId, [...input.groups]))
          : [];

      const requested = [
        ...new Set([...(input.devices ?? []), ...groupMembers.map((row) => row.deviceId)]),
      ];

      candidates = requested.flatMap((deviceId) => {
        const device = assignedById.get(deviceId);

        return device ? [device] : [];
      });
    }

    const targetFor = (
      device: DeviceRow,
      executionId: string,
      skippedReason: string | null,
    ): RunScriptTarget => ({
      executionId: ExecutionId.fromParam(executionId),
      deviceId: DeviceId.fromParam(device.id),
      deviceName: device.name,
      skippedReason,
    });

    const targetsByDevice = new Map<string, RunScriptTarget>();
    const eligible: DeviceRow[] = [];

    for (const device of candidates) {
      if (device.status !== "enrolled") {
        targetsByDevice.set(
          device.id,
          targetFor(device, "", "The device is not enrolled, so it cannot run a script."),
        );
        continue;
      }

      if (device.proto === "android") {
        targetsByDevice.set(
          device.id,
          targetFor(
            device,
            "",
            "Android Management API has no arbitrary-script command. Android scripts are unsupported.",
          ),
        );
        continue;
      }

      eligible.push(device);
    }

    if (eligible.length > 0) {
      const deviceIds = eligible.map((device) => device.id);

      // One sweep and one queued-row lookup for the whole fan-out instead of
      // three statements per device.
      yield* expireScriptExecutions(db, { now, scriptId: script.id, deviceIds });

      const existing = yield* db
        .select({ id: s.scriptExecution.id, deviceId: s.scriptExecution.deviceId })
        .from(s.scriptExecution)
        .where(
          and(
            eq(s.scriptExecution.organizationId, organizationId),
            eq(s.scriptExecution.scriptId, script.id),
            inArray(s.scriptExecution.deviceId, deviceIds),
            eq(s.scriptExecution.status, "queued"),
          ),
        )
        .orderBy(asc(s.scriptExecution.createdAt));
      const queuedByDevice = new Map<string, string>();

      for (const row of existing)
        if (!queuedByDevice.has(row.deviceId)) queuedByDevice.set(row.deviceId, row.id);

      const toInsert = eligible.filter((device) => !queuedByDevice.has(device.id));
      const dedupeKey = yield* manualDedupeKey(script.id);

      for (let index = 0; index < toInsert.length; index += 100) {
        const batch = toInsert.slice(index, index + 100);
        const rows = batch.map((device) => ({
          id: ExecutionId.make(),
          organizationId,
          scriptId: script.id,
          deviceId: device.id,
          triggerType: "manual" as const,
          status: "queued" as const,
          dedupeKey,
          requestedByAccountId: userId,
          exitCode: null,
          stdout: null,
          stderr: null,
          stdoutTruncated: false,
          stderrTruncated: false,
          durationMs: null,
          resultDetail: null,
          startedAt: null,
          finishedAt: null,
          expiresAt: new Date(now.getTime() + SCRIPT_RUN_EXPIRY_MS),
          createdAt: now,
          updatedAt: now,
        }));

        // A concurrent click may have won the unique index; this update is a
        // no-op on the existing winner, while truncation and constraint
        // failures still fail the chunk and are reported per device. The
        // read-back below resolves the winner's id.
        const inserted = yield* Effect.result(
          Effect.gen(function* () {
            yield* db
              .insert(s.scriptExecution)
              .values(rows)
              .onDuplicateKeyUpdate({ set: { updatedAt: now } });
          }),
        );

        if (Predicate.isTagged(inserted, "Failure")) {
          for (const device of batch)
            targetsByDevice.set(
              device.id,
              targetFor(
                device,
                "",
                "The script run could not be queued. Try again in a moment.",
              ),
            );

          continue;
        }

        for (const row of rows) queuedByDevice.set(row.deviceId, row.id);
      }

      // Resolve ids that a racing insert or the ignore rule may have changed.
      const stored = yield* db
        .select({ id: s.scriptExecution.id, deviceId: s.scriptExecution.deviceId })
        .from(s.scriptExecution)
        .where(
          and(
            eq(s.scriptExecution.organizationId, organizationId),
            eq(s.scriptExecution.scriptId, script.id),
            inArray(s.scriptExecution.deviceId, deviceIds),
            eq(s.scriptExecution.status, "queued"),
          ),
        )
        .orderBy(asc(s.scriptExecution.createdAt));
      const storedByDevice = new Map<string, string>();

      for (const row of stored)
        if (!storedByDevice.has(row.deviceId)) storedByDevice.set(row.deviceId, row.id);

      for (const device of eligible) {
        if (targetsByDevice.has(device.id)) continue;

        targetsByDevice.set(
          device.id,
          targetFor(
            device,
            storedByDevice.get(device.id) ?? queuedByDevice.get(device.id) ?? "",
            null,
          ),
        );
      }
    }

    const targets = candidates.map(
      (device) =>
        targetsByDevice.get(device.id) ??
        targetFor(device, "", "The device could not be queued."),
    );
    const queued = targets.filter((target) => !target.skippedReason).length;

    return { queued, skipped: targets.length - queued, targets };
  });

const executionInfo = (
  row: ExecutionRow,
  names: { readonly scriptName: string; readonly deviceName: string },
): ScriptExecutionInfo => ({
  id: ExecutionId.fromParam(row.id),
  scriptId: ScriptId.fromParam(row.scriptId),
  scriptName: names.scriptName,
  deviceId: DeviceId.fromParam(row.deviceId),
  deviceName: names.deviceName,
  trigger: Schema.decodeUnknownSync(ScriptTriggerType)(row.triggerType),
  status: Schema.decodeUnknownSync(ScriptExecutionStatus)(row.status),
  exitCode: row.exitCode,
  stdout: row.stdout ?? "",
  stderr: row.stderr ?? "",
  stdoutTruncated: row.stdoutTruncated,
  stderrTruncated: row.stderrTruncated,
  durationMs: row.durationMs,
  detail: row.resultDetail,
  startedAt: iso(row.startedAt),
  finishedAt: iso(row.finishedAt),
  createdAt: row.createdAt.toISOString(),
  expiresAt: iso(row.expiresAt),
});

export const listScriptExecutions = (
  db: EnterpriseDb,
  organizationId: string,
  scriptId: string,
  query: { readonly deviceId?: string; readonly limit?: number },
) =>
  Effect.gen(function* () {
    const limit = Math.min(
      Math.max(Math.trunc(query.limit ?? SCRIPT_EXECUTION_LIST_DEFAULT), 1),
      SCRIPT_EXECUTION_LIST_MAX,
    );

    const script = yield* scriptById(db, organizationId, scriptId);

    if (!script) return { executions: [], hasMore: false };

    const conditions = [
      eq(s.scriptExecution.organizationId, organizationId),
      eq(s.scriptExecution.scriptId, scriptId),
    ];

    if (query.deviceId) conditions.push(eq(s.scriptExecution.deviceId, query.deviceId));

    const rows = yield* db
      .select()
      .from(s.scriptExecution)
      .where(and(...conditions))
      .orderBy(desc(s.scriptExecution.createdAt))
      .limit(limit + 1);

    const deviceIds = [...new Set(rows.map((row) => row.deviceId))];

    const devices =
      deviceIds.length > 0
        ? yield* db
            .select({ id: s.device.id, name: s.device.name })
            .from(s.device)
            .where(
              and(eq(s.device.organizationId, organizationId), inArray(s.device.id, deviceIds)),
            )
        : [];

    const names = new Map(devices.map((device) => [device.id, device.name]));

    return {
      executions: rows.slice(0, limit).map((row) =>
        executionInfo(row, {
          scriptName: script.name,
          deviceName: names.get(row.deviceId) ?? "Unknown device",
        }),
      ),
      hasMore: rows.length > limit,
    };
  });

/**
 * Scripts and pending manual runs for one device. This is the poll endpoint the
 * agent uses for manual runs, and the only script channel on Windows (MDM has
 * no arbitrary-script CSP; Microsoft's own answer is an agent).
 */
export const scriptAgentSync = (
  db: EnterpriseDb,
  organizationId: string,
  deviceId: string,
  now: Date,
) =>
  Effect.gen(function* () {
    const organization = yield* db.query.organization.findFirst({
      where: { id: organizationId },
    });

    if (!organization?.scriptsEnabled) return { scripts: [] };

    const scripts = yield* db
      .select()
      .from(s.script)
      .where(and(eq(s.script.organizationId, organizationId), eq(s.script.enabled, true)))
      .orderBy(asc(s.script.name))
      .limit(SCRIPT_EXECUTION_LIST_MAX);

    if (scripts.length === 0) return { scripts: [] };

    const assignments = yield* db
      .select()
      .from(s.scriptAssignment)
      .where(eq(s.scriptAssignment.organizationId, organizationId));

    const memberships = yield* db
      .select({ groupId: s.groupDevice.groupId })
      .from(s.groupDevice)
      .where(eq(s.groupDevice.deviceId, deviceId));

    const assigned = resolveAssignedScriptIds(assignments, {
      deviceId,
      groupIds: new Set(memberships.map((row) => row.groupId)),
    });

    const candidates = scripts.filter((script) => assigned.has(script.id));

    if (candidates.length === 0) return { scripts: [] };

    yield* expireScriptExecutions(db, { now, deviceId });

    const pending = yield* db
      .select({
        id: s.scriptExecution.id,
        scriptId: s.scriptExecution.scriptId,
        expiresAt: s.scriptExecution.expiresAt,
      })
      .from(s.scriptExecution)
      .where(
        and(
          eq(s.scriptExecution.organizationId, organizationId),
          eq(s.scriptExecution.deviceId, deviceId),
          eq(s.scriptExecution.status, "queued"),
        ),
      )
      .orderBy(asc(s.scriptExecution.createdAt))
      .limit(SCRIPT_EXECUTION_LIST_MAX);

    const runByScript = new Map<string, { id: string; expiresAt: Date | null }>();

    for (const run of pending)
      if (!runByScript.has(run.scriptId)) runByScript.set(run.scriptId, run);

    const agentScripts: ScriptAgentScript[] = [];

    for (const script of candidates) {
      const run = runByScript.get(script.id);

      agentScripts.push({
        id: ScriptId.fromParam(script.id),
        name: script.name,
        language: script.language,
        // A compiled TypeScript script is delivered as JavaScript; its source
        // stays server-side. Shell scripts deliver their body as written.
        body: script.compiledBody ?? script.body,
        runAs: script.runAs,
        timeoutSeconds: script.timeoutSeconds,
        environment: [...environmentOf(script)],
        trigger: triggerOf(script),
        digest: yield* Effect.promise(() => scriptDigest(script)),
        runId: run?.id ? ExecutionId.fromParam(run.id) : null,
        runExpiresAt: iso(run?.expiresAt ?? null),
      });
    }

    return { scripts: agentScripts };
  });

export type ScriptResultIngestion = {
  readonly executionId: string;
  readonly duplicate: boolean;
  readonly status: "succeeded" | "failed";
  readonly scriptId: string;
};

const parseDate = (value: string | null | undefined): Date | null => {
  if (!value) return null;
  const date = new Date(value);

  return Number.isNaN(date.getTime()) ? null : date;
};

/**
 * Store one agent result.
 *
 * Identity has already been proven (signed device token) and the device row is
 * tenant-scoped by the caller. Output is re-capped and redacted here even
 * though the agent redacts too: the API is reachable by a compromised device
 * and must not trust the size or content of what it posts.
 */
export const recordScriptAgentResult = (
  db: EnterpriseDb,
  device: { readonly id: string; readonly organizationId: string },
  input: ScriptAgentResultRequest,
  now: Date,
) =>
  Effect.gen(function* () {
    const script = yield* scriptById(db, device.organizationId, input.scriptId);

    if (!script) return { problem: "Script not found" };

    const organization = yield* db.query.organization.findFirst({
      where: { id: device.organizationId },
    });

    if (!organization?.scriptsEnabled) return { problem: "Scripts are disabled for this tenant" };

    if (!input.runId.trim() || input.runId.length > 200)
      return { problem: "runId is required and must be at most 200 characters" };

    const secrets = scriptSecretValues(environmentOf(script));
    const stdout = capScriptOutput(input.stdout ?? "", secrets);
    const stderr = capScriptOutput(input.stderr ?? "", secrets);

    const detail =
      input.detail === undefined || input.detail === null
        ? null
        : capScriptOutput(input.detail, secrets, 2_000).text;

    const durationMs =
      input.durationMs !== undefined && input.durationMs !== null
        ? Math.max(0, Math.min(Math.trunc(input.durationMs), 24 * 60 * 60 * 1000))
        : null;

    const failed = input.timedOut === true || (input.exitCode ?? 0) !== 0;
    const status = failed ? ("failed" as const) : ("succeeded" as const);
    const dedupeKey = yield* sha256Effect(`agent\u0000${input.runId}`);

    const existing = yield* db
      .select({ id: s.scriptExecution.id, status: s.scriptExecution.status })
      .from(s.scriptExecution)
      .where(
        and(
          eq(s.scriptExecution.organizationId, device.organizationId),
          eq(s.scriptExecution.scriptId, script.id),
          eq(s.scriptExecution.deviceId, device.id),
          eq(s.scriptExecution.dedupeKey, dedupeKey),
        ),
      )
      .limit(1);

    if (existing.length > 0)
      return {
        executionId: existing[0].id,
        duplicate: true,
        status:
          existing[0].status === "succeeded" || existing[0].status === "failed"
            ? existing[0].status
            : status,
        scriptId: script.id,
      };

    // A device token must not fabricate a run for a script that was never
    // delivered to it. Assignment is the delivery path; an existing execution
    // row covers a run queued before the assignment was removed.
    if (!(yield* scriptAssignedToDevice(db, device.organizationId, device.id, script.id))) {
      const [known] = yield* db
        .select({ id: s.scriptExecution.id })
        .from(s.scriptExecution)
        .where(
          and(
            eq(s.scriptExecution.organizationId, device.organizationId),
            eq(s.scriptExecution.scriptId, script.id),
            eq(s.scriptExecution.deviceId, device.id),
            eq(s.scriptExecution.id, input.runId),
          ),
        )
        .limit(1);

      if (!known) return { problem: "Script is not assigned to this device" };
    }

    // A manual run carries the server execution id as its run id. Claim the
    // row, write the result and the device timeline entry in one transaction,
    // so a crash cannot leave a run `running` with no result.
    const executionId = yield* db.transaction((tx) =>
      Effect.gen(function* () {
        const claimed = yield* tx
          .update(s.scriptExecution)
          .set({ status: "running", dedupeKey, updatedAt: now })
          .where(
            and(
              eq(s.scriptExecution.id, input.runId),
              eq(s.scriptExecution.organizationId, device.organizationId),
              eq(s.scriptExecution.scriptId, script.id),
              eq(s.scriptExecution.deviceId, device.id),
              inArray(s.scriptExecution.status, ["queued", "sent", "running"]),
            ),
          );

        const claimedRow = claimed.affectedRows === 1;

        const executionId = claimedRow
          ? input.runId
          : ExecutionId.make();

        const values = {
          status,
          exitCode: input.exitCode ?? null,
          stdout: stdout.text,
          stderr: stderr.text,
          stdoutTruncated: stdout.truncated,
          stderrTruncated: stderr.truncated,
          durationMs,
          resultDetail: input.timedOut
            ? "The script exceeded its timeout and was stopped."
            : detail,
          startedAt: parseDate(input.startedAt),
          finishedAt: parseDate(input.finishedAt) ?? now,
          dedupeKey,
          updatedAt: now,
        } as const;

        if (claimedRow)
          yield* tx
            .update(s.scriptExecution)
            .set(values)
            .where(
              and(
                eq(s.scriptExecution.id, input.runId),
                eq(s.scriptExecution.organizationId, device.organizationId),
              ),
            );
        else
          yield* tx
            .insert(s.scriptExecution)
            .values({
              id: executionId,
              organizationId: device.organizationId,
              scriptId: script.id,
              deviceId: device.id,
              triggerType: input.trigger,
              requestedByAccountId: null,
              expiresAt: null,
              createdAt: now,
              ...values,
            })
            .onDuplicateKeyUpdate({ set: { updatedAt: now } });

        // One timeline entry per terminal run. Metadata is secret-free: no
        // output, no environment, no run identity.
        yield* tx.insert(s.auditLog).values({
          id: `sys_${crypto.randomUUID().replaceAll("-", "").slice(0, 21)}`,
          organizationId: device.organizationId,
          actorAccountId: null,
          actorEmail: "system",
          actorType: "system",
          category: "system",
          action: failed ? "script.run_failed" : "script.run_completed",
          targetType: "device",
          targetId: device.id,
          metadata: {
            scriptId: script.id,
            scriptName: script.name,
            trigger: input.trigger,
            status,
            exitCode: input.exitCode ?? null,
            durationMs,
            timedOut: input.timedOut === true,
          },
          createdAt: now,
        });

        return executionId;
      }),
    );

    // Scripts can own attribute values: a successful run's stdout is mapped
    // through the declared bindings, and a failed run records why the value
    // could not refresh. This is the only write path for script attributes,
    // and "Collect now" reaches it by queueing a normal manual run.
    yield* collectScriptAttributeValues(db, {
      organizationId: device.organizationId,
      deviceId: device.id,
      script: { id: script.id, name: script.name },
      executionId,
      stdout: stdout.text,
      failure:
        status === "failed"
          ? input.timedOut === true
            ? "The script exceeded its timeout, so no attribute values were collected."
            : `The script exited with code ${input.exitCode ?? "unknown"}, so no attribute values were collected.`
          : null,
      now,
    });

    return { executionId, duplicate: false, status, scriptId: script.id };
  });

export const getScriptSettings = (organization: {
  readonly scriptsEnabled: boolean;
}): ScriptSettings => ({ enabled: organization.scriptsEnabled });

/** Terminal execution retention used by maintenance. */
export const scriptExecutionRetentionCutoff = (
  now: Date,
  retentionDays = SCRIPT_EXECUTION_RETENTION_DAYS,
): Date | null => (retentionDays > 0 ? new Date(now.getTime() - retentionDays * day) : null);

export type ScriptSweepResult = {
  readonly expired: number;
  readonly pruned: number;
};

/** Expire stale queued runs, then prune terminal history past retention. */
export const sweepScriptExecutions = (
  db: EnterpriseDb,
  options: { readonly now: Date; readonly retentionDays?: number },
) =>
  Effect.gen(function* () {
    const expired = yield* expireScriptExecutions(db, { now: options.now });
    const cutoff = scriptExecutionRetentionCutoff(options.now, options.retentionDays);

    if (!cutoff) return { expired, pruned: 0 };

    const prunable = yield* db
      .select({ id: s.scriptExecution.id })
      .from(s.scriptExecution)
      .where(
        and(
          lt(s.scriptExecution.updatedAt, cutoff),
          inArray(s.scriptExecution.status, [...SCRIPT_TERMINAL_STATUSES]),
        ),
      )
      .limit(SCRIPT_EXECUTION_SWEEP_LIMIT);

    if (prunable.length === 0) return { expired, pruned: 0 };

    yield* db.delete(s.scriptExecution).where(
      inArray(
        s.scriptExecution.id,
        prunable.map((row) => row.id),
      ),
    );

    return { expired, pruned: prunable.length };
  });

/** Whether a queued row is still deliverable. */
export const scriptExecutionIsDeliverable = (
  row: { readonly status: string; readonly expiresAt: Date | null },
  now: Date,
) => row.status === "queued" && !scriptExecutionIsExpired(row, now);
