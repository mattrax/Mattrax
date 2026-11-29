import type { TenantExportEnvelope } from "@mattrax/enterprise-domain/client";

/**
 * A decoded restore bundle compared with the tenant it will replace.
 *
 * Restore deletes and recreates every group, policy, application and
 * pre-registration, so names are the useful comparison key: ids are remapped
 * and a bundle from another deployment shares none of them. A name present in
 * both is recreated; one only in the tenant disappears; one only in the file
 * is new. `changed` marks shared names whose summary fields differ.
 */
export type RestoreCollectionKey = "groups" | "policies" | "applications" | "preRegistrations";

export type RestoreCollectionDiff = {
  /** False when the caller cannot read the current rows, so only counts show. */
  comparable: boolean;
  inFile: number;
  added: string[];
  removed: string[];
  changed: string[];
  unchanged: number;
};

export type RestoreProfileChange = {
  label: string;
  from: string;
  to: string;
};

export type RestorePreview = {
  exportedAt: string;
  source: { name: string; slug: string | null };
  totals: {
    groups: number;
    policies: number;
    applications: number;
    preRegistrations: number;
    deviceAssignments: number;
    userAssignments: number;
  };
  /** Uploaded application files never travel in a bundle; they need re-uploading. */
  uploadedApplications: number;
  /** Whether the bundle replaces the enrollment code and platform switches. */
  replacesEnrollment: boolean;
  profile: {
    comparable: boolean;
    changes: RestoreProfileChange[];
  };
  collections: Record<RestoreCollectionKey, RestoreCollectionDiff>;
};

type CurrentGroup = {
  name: string;
  notes?: string | null;
  kind?: string;
  directoryGroupId?: string | null;
};

type CurrentPolicy = {
  name: string;
  notes?: string | null;
  enabled?: boolean;
  configurationCount?: number;
  configurations?: object;
};

type CurrentApplication = {
  name: string;
  platform?: string;
  bundleId?: string | null;
  version?: string | null;
  source?: string;
};

type CurrentPreRegistration = {
  serial: string;
  name?: string | null;
  assetTag?: string | null;
};

export type RestoreCurrentProfile = {
  name?: string;
  slug?: string;
  displayName?: string | null;
  supportEmail?: string | null;
  brandColor?: string | null;
  logo?: string | null;
} | null;

export type RestoreCurrentState = {
  profile?: RestoreCurrentProfile | undefined;
  groups?: ReadonlyArray<CurrentGroup> | undefined;
  policies?: ReadonlyArray<CurrentPolicy> | undefined;
  applications?: ReadonlyArray<CurrentApplication> | undefined;
  preRegistrations?: ReadonlyArray<CurrentPreRegistration> | undefined;
};

const normalize = (value: string | null | undefined) => (value ?? "").trim().toLowerCase();

const display = (value: string | null | undefined) => (value ?? "").trim();

const compare = <Next, Current>(
  current: ReadonlyArray<Current> | undefined,
  next: ReadonlyArray<Next>,
  identity: (row: Next | Current) => string,
  label: (row: Next) => string,
  signature: (row: Next | Current) => string,
  currentLabel: (row: Current) => string,
): RestoreCollectionDiff => {
  if (!current)
    return {
      comparable: false,
      inFile: next.length,
      added: next.flatMap((row) => {
        const value = label(row);

        return value ? [value] : [];
      }),
      removed: [],
      changed: [],
      unchanged: 0,
    };

  const byIdentity = <Row>(rows: ReadonlyArray<Row>, readIdentity: (row: Row) => string) => {
    const map = new Map<string, Row>();

    for (const row of rows) {
      const key = normalize(readIdentity(row));

      if (key && !map.has(key)) map.set(key, row);
    }

    return map;
  };

  const before = byIdentity(current, identity);
  const after = byIdentity(next, identity);
  const added: string[] = [];
  const changed: string[] = [];
  const removed: string[] = [];
  let unchanged = 0;

  for (const [key, row] of after) {
    const existing = before.get(key);

    if (!existing) added.push(label(row));
    else if (signature(existing) !== signature(row)) changed.push(label(row));
    else unchanged += 1;
  }

  for (const [key, row] of before) if (!after.has(key)) removed.push(currentLabel(row));

  return {
    comparable: true,
    inFile: next.length,
    added,
    removed,
    changed,
    unchanged,
  };
};

const shownProfileValue = (value: string | null | undefined) => (value ?? "").trim();

/**
 * Build the restore preview from a validated export envelope. `current` is
 * optional per collection: a role that cannot read groups still gets the
 * bundle summary, just without a name-level diff for that collection.
 */
export const previewTenantRestore = (
  bundle: TenantExportEnvelope,
  current: RestoreCurrentState = {},
): RestorePreview => {
  const groups = compare(
    current.groups,
    bundle.groups,
    (row) => row.name,
    (row) => row.name,
    (row) =>
      [row.kind ?? "manual", display(row.notes), display(row.directoryGroupId)].join("\u0000"),
    (row) => row.name,
  );

  const policies = compare(
    current.policies,
    bundle.policies,
    (row) => row.name,
    (row) => row.name,
    (row) =>
      [
        row.enabled === false ? "disabled" : "enabled",
        display(row.notes),
        String(
          "configurationCount" in row
            ? (row.configurationCount ?? 0)
            : Object.keys(row.configurations ?? {}).length,
        ),
      ].join("\u0000"),
    (row) => row.name,
  );

  const applications = compare(
    current.applications,
    bundle.applications,
    (row) => row.name,
    (row) => row.name,
    (row) =>
      [row.platform ?? "", display(row.bundleId), display(row.version), row.source ?? ""].join(
        "\u0000",
      ),
    (row) => row.name,
  );

  // A pre-registration is identified by serial; names are metadata.
  const preRegistrations = compare(
    current.preRegistrations,
    bundle.preRegistrations,
    (row) => row.serial,
    (row) => row.serial || display(row.name),
    (row) => [display(row.name), display(row.assetTag)].join("\u0000"),
    (row) => row.serial || display(row.name),
  );

  const profile = current.profile;
  const profileChanges: RestoreProfileChange[] = [];
  // The slug is deliberately absent: restore keeps the tenant URL.
  const profileFields = [
    ["name", "Tenant name"],
    ["displayName", "Display name"],
    ["supportEmail", "Support email"],
    ["brandColor", "Brand colour"],
    ["logo", "Logo"],
  ] as const;

  if (profile) {
    for (const [field, label] of profileFields) {
      const from = shownProfileValue(profile[field]);
      const to = shownProfileValue(bundle.tenant[field]);

      if (from !== to)
        profileChanges.push({
          label,
          // A logo is an embedded data URL, so show only whether it is set.
          from: field === "logo" ? (from ? "set" : "none") : from,
          to: field === "logo" ? (to ? "set" : "none") : to,
        });
    }
  }

  return {
    exportedAt: bundle.exportedAt,
    source: {
      name: bundle.tenant.name,
      slug: bundle.tenant.slug ?? null,
    },
    totals: {
      groups: bundle.groups.length,
      policies: bundle.policies.length,
      applications: bundle.applications.length,
      preRegistrations: bundle.preRegistrations.length,
      deviceAssignments: bundle.deviceAssignments?.length ?? 0,
      userAssignments: bundle.userAssignments?.length ?? 0,
    },
    uploadedApplications: bundle.applications.filter(
      (application) =>
        application.source === "upload" ||
        application.installers?.some((installer) => installer.source === "upload"),
    ).length,
    replacesEnrollment: Boolean(bundle.enrollment),
    profile: {
      comparable: Boolean(profile),
      changes: profileChanges,
    },
    collections: {
      groups,
      policies,
      applications,
      preRegistrations,
    },
  };
};
