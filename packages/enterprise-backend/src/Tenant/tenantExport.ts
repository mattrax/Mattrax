import { Effect } from "effect";
import { TENANT_EXPORT_VERSION } from "@mattrax/enterprise-domain";
import type {
  TenantExportApplication,
  TenantExportAuditEntry,
  TenantExportCertificate,
  TenantExportDeviceAssignment,
  TenantExportDirectoryUser,
  TenantExportEnvelope,
  TenantExportEnrollment,
  TenantExportGroup,
  TenantExportMember,
  TenantExportPolicy,
  TenantExportPreRegistration,
  TenantExportUserAssignment,
  TenantExportUserGroupAssignment,
} from "@mattrax/enterprise-domain";
import { exportFilename, exportProfile, readExportSectionPage } from "./tenantExportStream.ts";
import type { ExportOptions } from "./tenantExportStream.ts";
import type { EnterpriseDb, EnterpriseOrganization } from "../schema.ts";

export type TenantExportBundle = {
  readonly body: string;
  readonly filename: string;
  readonly version: number;
  readonly counts: {
    readonly members: number;
    readonly groups: number;
    readonly policies: number;
    readonly applications: number;
    readonly preRegistrations: number;
    readonly certificates: number;
  };
  readonly bundle: TenantExportEnvelope;
};

type SectionTypes = {
  members: TenantExportMember;
  groups: TenantExportGroup;
  policies: TenantExportPolicy;
  applications: TenantExportApplication;
  deviceAssignments: TenantExportDeviceAssignment;
  directoryUsers: TenantExportDirectoryUser;
  userAssignments: TenantExportUserAssignment;
  userGroupAssignments: TenantExportUserGroupAssignment;
  enrollment: TenantExportEnrollment;
  preRegistrations: TenantExportPreRegistration;
  scepCertificates: TenantExportCertificate;
  auditLog: TenantExportAuditEntry;
};

/**
 * Assemble the versioned bundle shared by the download endpoint and the
 * scheduled/manual backup job.
 *
 * The heavy lifting lives in `tenantExportStream`: this collector asks for the
 * same bounded pages the resumable writer uses, so a synchronous caller and a
 * chunked background job cannot drift in shape. A deployment that needs the
 * bundle in memory pays for it here; the background job writes each page
 * instead.
 */
export const buildTenantExport = (
  db: EnterpriseDb,
  organization: EnterpriseOrganization,
  options: ExportOptions & { readonly now?: Date } = {},
): Effect.Effect<TenantExportBundle, unknown> =>
  Effect.gen(function* () {
    const exportedAt = options.now ?? new Date();

    const collect = <K extends keyof SectionTypes>(
      section: K,
    ): Effect.Effect<Array<SectionTypes[K]>, unknown> =>
      Effect.gen(function* () {
        const items: Array<SectionTypes[K]> = [];
        let offset = 0;

        for (;;) {
          const page = yield* readExportSectionPage(db, organization, section, offset, options);
          items.push(...(page.items as Array<SectionTypes[K]>));

          if (page.next === null) break;
          offset = page.next;
        }

        return items;
      });

    const members = yield* collect("members");
    const groups = yield* collect("groups");
    const policies = yield* collect("policies");
    const applications = yield* collect("applications");
    const deviceAssignments = yield* collect("deviceAssignments");
    const directoryUsers = yield* collect("directoryUsers");
    const userAssignments = yield* collect("userAssignments");
    const userGroupAssignments = yield* collect("userGroupAssignments");
    const enrollment = (yield* collect("enrollment"))[0];
    const preRegistrations = yield* collect("preRegistrations");
    const scepCertificates = yield* collect("scepCertificates");

    let auditLog: TenantExportAuditEntry[] | undefined;
    let auditTruncated: boolean | undefined;

    if (options.includeAudit) {
      auditLog = yield* collect("auditLog");

      const truncated = yield* readExportSectionPage(
        db,
        organization,
        "auditTruncated",
        0,
        options,
      );

      if (truncated.items.length > 0) auditTruncated = Boolean(truncated.items[0]);
    }

    const envelope: TenantExportEnvelope = {
      version: TENANT_EXPORT_VERSION,
      exportedAt: exportedAt.toISOString(),
      tenant: exportProfile(organization),
      members,
      groups,
      policies,
      applications,
      deviceAssignments,
      directoryUsers,
      userAssignments,
      userGroupAssignments,
      ...(enrollment ? { enrollment } : {}),
      preRegistrations,
      scepCertificates,
      ...(auditLog ? { auditLog } : {}),
      ...(auditTruncated === undefined ? {} : { auditTruncated }),
    };

    return {
      body: JSON.stringify(envelope, null, 2),
      filename: exportFilename(organization, exportedAt),
      version: TENANT_EXPORT_VERSION,
      counts: {
        members: members.length,
        groups: groups.length,
        policies: policies.length,
        applications: applications.length,
        preRegistrations: preRegistrations.length,
        certificates: scepCertificates.length,
      },
      bundle: envelope,
    };
  });
