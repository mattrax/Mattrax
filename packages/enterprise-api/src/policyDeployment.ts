import { DeviceId } from "@mattrax/crypto";
import type {
  PolicyDeploymentCounts,
  PolicyDeploymentDevice,
  PolicyDeploymentDeviceStatus,
  PolicyDeploymentPlatform,
  PolicyDeliveryState,
} from "@mattrax/enterprise-domain";
import { splitConfigurationDeclarationIdentifier } from "@mattrax/mdm-core";
import { isDeclarableAppleKind, resolveAppleDeviceDelivery } from "./policyList.js";
import type { PolicyDeclarationReport, PolicyDeliveryConfiguration } from "./policyList.js";

/**
 * Per-device deployment progress for one saved policy version.
 *
 * The version's snapshot is authoritative for what was deployed: a later save
 * must not make an older version look delivered. Scope is resolved from the
 * current assignment graph, because the scope itself is not snapshotted; a
 * device that still reports the version but has left the scope is surfaced as
 * "not-in-scope" instead of being silently dropped.
 *
 * Only Apple devices on the DDM path report declarations. Windows, Android and
 * legacy-profile Apple devices are untracked: they are in the fan-out and are
 * counted, but no code path is allowed to call them delivered. A successful
 * legacy profile install command is recorded as evidence time only; the status
 * stays untracked.
 */

export type PolicyDeploymentDeviceRow = {
  readonly id: string;
  readonly name: string;
  readonly proto: string;
  readonly declarationMode?: string | null;
};

export type PolicyDeploymentCommand = {
  readonly deviceId: string;
  readonly requestType: string;
  readonly status: string;
  readonly updatedAt: string;
};

export type PolicyDeploymentInput = {
  readonly policyId: string;
  readonly version: number;
  /**
   * Configuration kinds from the version's snapshot, including Windows and
   * Android kinds. Only declarable Apple device kinds can produce evidence.
   */
  readonly configurations: ReadonlyArray<PolicyDeliveryConfiguration>;
  /** The version only has user-scoped kinds, which device reports never see. */
  readonly hasUserScopedConfigurations?: boolean;
  /** Devices in the policy's current scope. */
  readonly devices: ReadonlyArray<PolicyDeploymentDeviceRow>;
  /**
   * Devices the assignment graph reaches but the current scope excludes. A row
   * is reported only when it still holds a declaration for this policy.
   */
  readonly outOfScopeDevices?: ReadonlyArray<PolicyDeploymentDeviceRow>;
  /** Declaration reports for every device above, from every policy. */
  readonly declarations: ReadonlyArray<PolicyDeclarationReport>;
  /** Apple command history for legacy devices in scope. */
  readonly commands?: ReadonlyArray<PolicyDeploymentCommand>;
};

export type PolicyDeploymentResolution = {
  readonly state: PolicyDeliveryState;
  readonly counts: PolicyDeploymentCounts;
  readonly devices: ReadonlyArray<PolicyDeploymentDevice>;
};

/**
 * How long one resolved deployment is reused for pagination. The dashboard asks
 * for a new offset page on every scroll, and each request used to rebuild the
 * whole assignment graph, declarations and command history before slicing.
 */
export const POLICY_DEPLOYMENT_RESOLUTION_TTL_MS = 10_000;

const DEFAULT_RESOLUTION_CACHE_ENTRIES = 100;

export type PolicyDeploymentResolutionCacheOptions = {
  /** Age at which a resolved page set is dropped. Defaults to the exported TTL. */
  readonly ttlMs?: number;
  /** Least-recently-used eviction threshold. Defaults to 100 deployments. */
  readonly maxEntries?: number;
};

/**
 * Short-lived per-service cache of resolved deployment pages.
 *
 * Deployment snapshots are immutable, but the current scope and declaration
 * evidence are not, so entries live for only a few seconds. That is enough to
 * make paging through one deployment cost a slice instead of another fleet
 * expansion, while a scope or evidence change becomes visible on the next
 * refresh. A durable per-device evidence table would remove the cold-page cost
 * entirely; that needs a schema and invalidation design, so it is deliberately
 * not invented here.
 */
export class PolicyDeploymentResolutionCache {
  private readonly entries = new Map<
    string,
    { resolution: PolicyDeploymentResolution; storedAt: number }
  >();
  private readonly ttlMs: number;
  private readonly maxEntries: number;

  constructor(options: PolicyDeploymentResolutionCacheOptions = {}) {
    this.ttlMs =
      options.ttlMs !== undefined && Number.isFinite(options.ttlMs) && options.ttlMs >= 0
        ? options.ttlMs
        : POLICY_DEPLOYMENT_RESOLUTION_TTL_MS;
    this.maxEntries =
      options.maxEntries !== undefined && options.maxEntries > 0
        ? Math.floor(options.maxEntries)
        : DEFAULT_RESOLUTION_CACHE_ENTRIES;
  }

  get(deploymentId: string, now: Date = new Date()): PolicyDeploymentResolution | undefined {
    const entry = this.entries.get(deploymentId);

    if (!entry) return undefined;

    if (now.getTime() - entry.storedAt >= this.ttlMs) {
      this.entries.delete(deploymentId);

      return undefined;
    }

    this.entries.delete(deploymentId);
    this.entries.set(deploymentId, entry);

    return entry.resolution;
  }

  set(deploymentId: string, resolution: PolicyDeploymentResolution, now: Date = new Date()): void {
    this.entries.delete(deploymentId);
    this.entries.set(deploymentId, { resolution, storedAt: now.getTime() });

    while (this.entries.size > this.maxEntries) {
      const oldest = this.entries.keys().next().value;

      if (oldest === undefined) break;

      this.entries.delete(oldest);
    }
  }

  clear(): void {
    this.entries.clear();
  }
}

const platformOf = (proto: string): PolicyDeploymentPlatform => {
  switch (proto) {
    case "win":
      return "windows";
    case "android":
      return "android";
    default:
      return "apple";
  }
};

const isTrackedApple = (device: PolicyDeploymentDeviceRow) =>
  device.proto === "apple" && device.declarationMode !== "legacy";

/** The device is an Apple device on the legacy .mobileconfig path. */
const isLegacyApple = (device: PolicyDeploymentDeviceRow) =>
  device.proto === "apple" && device.declarationMode === "legacy";

const latestInstall = (commands: ReadonlyArray<PolicyDeploymentCommand>) => {
  let latest: string | null = null;

  for (const command of commands) {
    if (command.requestType !== "InstallProfile" || command.status !== "succeeded") continue;

    if (!latest || command.updatedAt > latest) latest = command.updatedAt;
  }

  return latest;
};

const plural = (count: number, singular: string, pluralForm: string) =>
  String(count) + " " + (count === 1 ? singular : pluralForm);

const kindList = (kinds: ReadonlyArray<string>) => kinds.join(", ");

/** Status rank: the devices an operator has to act on come first. */
const statusRank: Record<PolicyDeploymentDeviceStatus, number> = {
  failed: 0,
  pending: 1,
  delivered: 2,
  untracked: 3,
  "not-applicable": 4,
  "not-in-scope": 5,
};

const byActionFirst = (left: PolicyDeploymentDevice, right: PolicyDeploymentDevice) =>
  statusRank[left.status] - statusRank[right.status] ||
  left.name.localeCompare(right.name, undefined, { sensitivity: "base" }) ||
  left.deviceId.localeCompare(right.deviceId);

const trackedRow = (args: {
  readonly device: PolicyDeploymentDeviceRow;
  readonly delivery: ReturnType<typeof resolveAppleDeviceDelivery>;
  readonly configurations: number;
}): PolicyDeploymentDevice => {
  const { device, delivery, configurations } = args;
  const applicableKinds = configurations - delivery.overriddenKinds;

  switch (delivery.status) {
    case "failed":
      return {
        deviceId: DeviceId.fromParam(device.id),
        name: device.name,
        platform: "apple",
        status: "failed",
        applicableKinds,
        deliveredKinds: delivery.deliveredKinds,
        lastEvidenceAt: delivery.lastEvidenceAt,
        reason: "Invalid declaration: " + kindList(delivery.failedKinds) + ".",
      };
    case "delivered":
      return {
        deviceId: DeviceId.fromParam(device.id),
        name: device.name,
        platform: "apple",
        status: "delivered",
        applicableKinds,
        deliveredKinds: delivery.deliveredKinds,
        lastEvidenceAt: delivery.lastEvidenceAt,
        reason:
          configurations === 1
            ? "The configuration is reported valid and active."
            : "All " +
              plural(configurations, "configuration is", "configurations are") +
              " reported valid and active.",
      };
    case "not-applicable":
      return {
        deviceId: DeviceId.fromParam(device.id),
        name: device.name,
        platform: "apple",
        status: "not-applicable",
        applicableKinds: 0,
        deliveredKinds: 0,
        lastEvidenceAt: delivery.lastEvidenceAt,
        reason: "Every configuration is provided by another policy.",
      };
    case "pending":
      return {
        deviceId: DeviceId.fromParam(device.id),
        name: device.name,
        platform: "apple",
        status: "pending",
        applicableKinds,
        deliveredKinds: delivery.deliveredKinds,
        lastEvidenceAt: delivery.lastEvidenceAt,
        reason:
          delivery.deliveredKinds === 0
            ? "No report for this version yet."
            : String(delivery.deliveredKinds) +
              " of " +
              String(applicableKinds) +
              " configurations reported.",
      };
  }
};

/**
 * Resolve one deployment version into per-device statuses and counts.
 *
 * The returned rows are ordered action-needed first, then by name, so the
 * handler can slice a stable page without re-sorting.
 */
export const resolvePolicyDeployment = (
  input: PolicyDeploymentInput,
): PolicyDeploymentResolution => {
  const configurations = input.configurations.filter((row) => isDeclarableAppleKind(row.kind));
  const scopedIds = new Set(input.devices.map((device) => device.id));

  const declarationsByDevice = new Map<string, Array<PolicyDeclarationReport>>();

  for (const declaration of input.declarations) {
    const list = declarationsByDevice.get(declaration.deviceId) ?? [];

    list.push(declaration);
    declarationsByDevice.set(declaration.deviceId, list);
  }

  const commandsByDevice = new Map<string, Array<PolicyDeploymentCommand>>();

  for (const command of input.commands ?? []) {
    const list = commandsByDevice.get(command.deviceId) ?? [];

    list.push(command);
    commandsByDevice.set(command.deviceId, list);
  }

  const evidenceDeviceIds = new Set(
    input.declarations
      .filter(
        (declaration) =>
          splitConfigurationDeclarationIdentifier(declaration.identifier).policyId ===
          input.policyId,
      )
      .map((declaration) => declaration.deviceId),
  );

  const rows: Array<PolicyDeploymentDevice> = [];

  for (const device of input.devices) {
    const platform = platformOf(device.proto);

    if (platform !== "apple") {
      rows.push({
        deviceId: DeviceId.fromParam(device.id),
        name: device.name,
        platform,
        status: "untracked",
        applicableKinds: 0,
        deliveredKinds: 0,
        lastEvidenceAt: null,
        reason:
          platform === "windows"
            ? "Windows does not report declaration status."
            : "Android does not report declaration status.",
      });
      continue;
    }

    if (isLegacyApple(device)) {
      const installedAt = latestInstall(commandsByDevice.get(device.id) ?? []);

      rows.push({
        deviceId: DeviceId.fromParam(device.id),
        name: device.name,
        platform: "apple",
        status: "untracked",
        applicableKinds: 0,
        deliveredKinds: 0,
        lastEvidenceAt: installedAt,
        reason: installedAt
          ? "A legacy profile install succeeded, but legacy profiles do not report declaration status."
          : "Legacy profiles do not report declaration status.",
      });
      continue;
    }

    if (configurations.length === 0) {
      rows.push({
        deviceId: DeviceId.fromParam(device.id),
        name: device.name,
        platform: "apple",
        status: "not-applicable",
        applicableKinds: 0,
        deliveredKinds: 0,
        lastEvidenceAt: null,
        reason:
          input.configurations.length === 0
            ? "This policy only has user-channel settings."
            : "This version has no Apple configuration kinds.",
      });
      continue;
    }

    const delivery = resolveAppleDeviceDelivery({
      policyId: input.policyId,
      configurations,
      declarations: declarationsByDevice.get(device.id) ?? [],
    });

    rows.push(
      trackedRow({
        device,
        delivery,
        configurations: configurations.length,
      }),
    );
  }

  for (const device of input.outOfScopeDevices ?? []) {
    if (scopedIds.has(device.id) || !evidenceDeviceIds.has(device.id)) continue;

    const delivery = resolveAppleDeviceDelivery({
      policyId: input.policyId,
      configurations,
      declarations: declarationsByDevice.get(device.id) ?? [],
    });

    rows.push({
      deviceId: DeviceId.fromParam(device.id),
      name: device.name,
      platform: platformOf(device.proto),
      status: "not-in-scope",
      applicableKinds: 0,
      deliveredKinds: delivery.deliveredKinds,
      lastEvidenceAt: delivery.lastEvidenceAt,
      reason: "No longer in the policy's scope, but still reports this version's declarations.",
    });
  }

  rows.sort(byActionFirst);

  const count = (status: PolicyDeploymentDeviceStatus) =>
    rows.filter((row) => row.status === status).length;

  const counts: PolicyDeploymentCounts = {
    total: rows.length,
    scoped: input.devices.length,
    delivered: count("delivered"),
    pending: count("pending"),
    failed: count("failed"),
    notApplicable: count("not-applicable"),
    untracked: count("untracked"),
    notInScope: count("not-in-scope"),
  };

  const trackedDevices = input.devices.filter(isTrackedApple).length;
  const applicable = counts.delivered + counts.pending + counts.failed;

  let state: PolicyDeliveryState;

  if (configurations.length === 0)
    state = input.hasUserScopedConfigurations ? "user-channel" : "no-configurations";
  else if (input.devices.length === 0) state = "no-devices";
  else if (trackedDevices === 0) state = "not-tracked";
  else if (applicable === 0) state = "not-applicable";
  else if (counts.delivered === applicable) state = "delivered";
  else if (counts.delivered > 0) state = "partial";
  else if (counts.failed > 0) state = "failed";
  else state = "pending";

  return { state, counts, devices: rows };
};
