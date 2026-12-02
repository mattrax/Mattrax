import { DeviceId, GroupId, InstallerId } from "@mattrax/crypto";
import type {
  ApplicationNode,
  PatchApplicationAssignmentsRequest,
  SaveApplicationRequest,
  WindowsDetectionRule,
} from "@mattrax/enterprise-domain/client";

/** The editor's installer row, with blank text for absent optional values. */
export type InstallerDraft = {
  id?: string;
  platform: "apple" | "win" | "android";
  source: "manifest" | "store" | "upload";
  bundleId: string;
  version: string;
  manifestUrl: string;
  storeId: string;
  minOsVersion: string;
  requiredCapability: string;
  /** Windows delivery mechanism; empty means infer from the source/file. */
  windowsKind: "" | "msi" | "msix" | "appx" | "store" | "win32";
  installCommand: string;
  uninstallCommand: string;
  installContext: "system" | "user";
  /** One JSON detection rule per line; see the Win32 fields in the dashboard. */
  detectionRules: string;
  /** One HTTPS dependency URL per line (MSIX framework packages). */
  dependencies: string;
  /** Comma-separated Win32 exit codes treated as success. */
  successReturnCodes: string;
  priority: string;
};

const parseDetectionRules = (value: string): WindowsDetectionRule[] | null => {
  const lines = value
    .split("\n")
    .map((line) => line.trim())
    .filter(Boolean);

  if (lines.length === 0) return null;

  try {
    return lines.map((line) => JSON.parse(line) as WindowsDetectionRule);
  } catch {
    return null;
  }
};

const parseSuccessReturnCodes = (value: string) => {
  const codes = value
    .split(",")
    .map((code) => code.trim())
    .filter(Boolean)
    .map(Number);

  return codes.length > 0 && codes.every((code) => Number.isSafeInteger(code) && code >= 0)
    ? codes
    : null;
};

export type ApplicationAssignmentPatch = PatchApplicationAssignmentsRequest;

/** Diff against the loaded row before an optimistic write can hide the change. */
export const applicationAssignmentDiff = (
  current:
    | {
        readonly groups: ReadonlyArray<{ readonly id: string }>;
        readonly userGroups: ReadonlyArray<{ readonly id: string }>;
        readonly devices: ReadonlyArray<{ readonly id: string }>;
      }
    | undefined,
  next: {
    readonly groups: ReadonlySet<string>;
    readonly userGroups: ReadonlySet<string>;
    readonly devices: ReadonlySet<string>;
  },
): ApplicationAssignmentPatch | undefined => {
  const oldGroups = current?.groups.map((group) => group.id) ?? [];
  const oldUserGroups = current?.userGroups.map((group) => group.id) ?? [];
  const oldDevices = current?.devices.map((device) => device.id) ?? [];
  const assignGroups = [...next.groups].filter((id) => !oldGroups.includes(id));
  const assignUserGroups = [...next.userGroups].filter((id) => !oldUserGroups.includes(id));
  const assignDevices = [...next.devices].filter((id) => !oldDevices.includes(id));
  const unassignGroups = oldGroups.filter((id) => !next.groups.has(id));
  const unassignUserGroups = oldUserGroups.filter((id) => !next.userGroups.has(id));
  const unassignDevices = oldDevices.filter((id) => !next.devices.has(id));

  if (
    assignGroups.length +
      assignUserGroups.length +
      assignDevices.length +
      unassignGroups.length +
      unassignUserGroups.length +
      unassignDevices.length ===
    0
  )
    return undefined;

  return {
    assign: {
      groups: assignGroups.map((id) => GroupId.fromParam(id)),
      userGroups: assignUserGroups.map((id) => GroupId.fromParam(id)),
      devices: assignDevices.map((id) => DeviceId.fromParam(id)),
    },
    unassign: {
      groups: unassignGroups.map((id) => GroupId.fromParam(id)),
      userGroups: unassignUserGroups.map((id) => GroupId.fromParam(id)),
      devices: unassignDevices.map((id) => DeviceId.fromParam(id)),
    },
  };
};

export type ApplicationSaveDraft = {
  name: string;
  notes: string | null;
  /** End-user Self Service copy; never the internal notes. */
  selfServiceDescription: string | null;
  removeOnUnassign: boolean;
  expectedUpdatedAt?: string;
  installers: InstallerDraft[];
  groups: ApplicationNode["groups"];
  userGroups: ApplicationNode["userGroups"];
  devices: ApplicationNode["devices"];
  /** Omitted fields keep their current value. */
  metadataPatch?: Omit<SaveApplicationRequest, "assignments" | "expectedUpdatedAt">;
  assignmentPatch?: ApplicationAssignmentPatch;
};

/** Comparable form of an installer draft; empty text is the same as absent. */
const installerDraftSignature = (installer: InstallerDraft) =>
  JSON.stringify([
    installer.id ?? null,
    installer.platform,
    installer.source,
    installer.bundleId.trim(),
    installer.version.trim(),
    installer.manifestUrl.trim(),
    installer.storeId.trim(),
    installer.minOsVersion.trim(),
    installer.requiredCapability.trim(),
    installer.windowsKind,
    installer.installCommand.trim(),
    installer.uninstallCommand.trim(),
    installer.installContext,
    installer.detectionRules.trim(),
    installer.dependencies.trim(),
    installer.successReturnCodes.trim(),
    Number(installer.priority) || 0,
  ]);

const installerDraftsChanged = (
  current: ApplicationNode["installers"],
  next: ReadonlyArray<InstallerDraft>,
) =>
  current.length !== next.length ||
  current.some(
    (installer, index) =>
      installerDraftSignature(installerDraft(installer)) !== installerDraftSignature(next[index]!),
  );

const installerDraftPayload = (installer: InstallerDraft) => ({
  ...(installer.id ? { id: InstallerId.fromParam(installer.id) } : {}),
  platform: installer.platform,
  source: installer.source,
  bundleId: installer.bundleId || null,
  version: installer.version || null,
  manifestUrl: installer.manifestUrl || null,
  storeId: installer.storeId || null,
  minOsVersion: installer.minOsVersion || null,
  requiredCapability: installer.requiredCapability || null,
  windowsKind: installer.windowsKind || null,
  installCommand: installer.installCommand || null,
  uninstallCommand: installer.uninstallCommand || null,
  installContext: installer.platform === "win" ? installer.installContext : null,
  detectionRules: parseDetectionRules(installer.detectionRules),
  dependencies:
    installer.dependencies
      .split("\n")
      .map((value) => value.trim())
      .filter(Boolean)
      .map((value) => value) || null,
  successReturnCodes: parseSuccessReturnCodes(installer.successReturnCodes),
  priority: Number(installer.priority) || 0,
});

/**
 * Build the metadata/installer patch, or nothing when only assignments moved.
 * The dashboard always holds the full record, so comparing against the loaded
 * row is what keeps an assignment-only save from rewriting metadata.
 */
export const applicationMetadataPatch = (
  current: ApplicationNode | undefined,
  draft: Pick<
    ApplicationSaveDraft,
    "name" | "notes" | "selfServiceDescription" | "removeOnUnassign" | "installers"
  >,
): Omit<SaveApplicationRequest, "assignments" | "expectedUpdatedAt"> | undefined => {
  if (!current) return undefined;

  const patch = {
    ...(draft.name !== current.name ? { name: draft.name } : {}),
    ...((draft.notes ?? "") !== (current.notes ?? "") ? { notes: draft.notes } : {}),
    ...((draft.selfServiceDescription ?? "") !== (current.selfServiceDescription ?? "")
      ? { selfServiceDescription: draft.selfServiceDescription }
      : {}),
    ...(draft.removeOnUnassign !== (current.removeOnUnassign ?? false)
      ? { removeOnUnassign: draft.removeOnUnassign }
      : {}),
    ...(installerDraftsChanged(current.installers, draft.installers)
      ? { installers: draft.installers.map(installerDraftPayload) }
      : {}),
  } satisfies Omit<SaveApplicationRequest, "assignments" | "expectedUpdatedAt">;

  return Object.keys(patch).length > 0 ? patch : undefined;
};

export const installerDraft = (value: ApplicationNode["installers"][number]): InstallerDraft => ({
  id: value.id,
  platform: value.platform,
  source: value.source,
  bundleId: value.bundleId ?? "",
  version: value.version ?? "",
  manifestUrl: value.manifestUrl ?? "",
  storeId: value.storeId ?? "",
  minOsVersion: value.minOsVersion ?? "",
  requiredCapability: value.requiredCapability ?? "",
  windowsKind: value.windowsKind ?? "",
  installCommand: value.installCommand ?? "",
  uninstallCommand: value.uninstallCommand ?? "",
  installContext: value.installContext ?? "system",
  detectionRules: (value.detectionRules ?? []).map((rule) => JSON.stringify(rule)).join("\n"),
  dependencies: (value.dependencies ?? []).join("\n"),
  successReturnCodes: (value.successReturnCodes ?? [0, 3010]).join(", "),
  priority: String(value.priority),
});

/**
 * One request body for the application editor.
 *
 * Metadata, installers and assignment deltas travel together so the server can
 * commit them in one transaction. Omitted metadata fields keep their current
 * value; an omitted assignment patch means the save did not move assignments.
 */
export const buildApplicationSaveRequest = (
  draft: ApplicationSaveDraft,
): SaveApplicationRequest => ({
  ...draft.metadataPatch,
  ...(draft.assignmentPatch === undefined ? {} : { assignments: draft.assignmentPatch }),
  expectedUpdatedAt: draft.expectedUpdatedAt,
});
