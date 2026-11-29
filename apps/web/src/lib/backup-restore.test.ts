import { describe, expect, it } from "vitest";
import type { TenantExportEnvelope } from "@mattrax/enterprise-domain/client";
import { previewTenantRestore } from "./backup-restore";

const bundle: TenantExportEnvelope = {
  version: 1,
  exportedAt: "2026-11-20T10:00:00.000Z",
  tenant: { name: "Acme", slug: "acme", displayName: "Acme New" },
  members: [],
  groups: [
    { key: "g1", name: "All devices", notes: null, policyKeys: [] },
    { key: "g2", name: "Sales", policyKeys: [] },
  ],
  policies: [
    {
      key: "p1",
      name: "Baseline",
      notes: "new note",
      enabled: true,
      configurations: { passcode: {} },
    },
  ],
  applications: [
    {
      key: "a1",
      name: "Slack",
      platform: "apple",
      source: "upload",
      groupKeys: [],
    },
  ],
  preRegistrations: [
    { serial: "S1", name: "Laptop" },
    { serial: "S2", name: "New laptop" },
  ],
  scepCertificates: [],
  deviceAssignments: [
    { deviceKey: "device-1", policyKeys: [], excludedPolicyKeys: [], applicationKeys: [] },
  ],
};

describe("restore preview", () => {
  it("matches collections by normalised name and reports added, removed and changed rows", () => {
    const preview = previewTenantRestore(bundle, {
      organizationId: "org-1",
      profile: {
        name: "Acme",
        // Restore keeps the tenant URL, so a differing slug is not a change.
        slug: "old-slug",
        displayName: "Acme Old",
      },
      groups: [{ name: " all devices " }, { name: "Old group" }],
      policies: [
        {
          name: "Baseline",
          notes: "old note",
          enabled: true,
          configurationCount: 1,
        },
      ],
      applications: [{ name: "Slack", platform: "apple", source: "store" }],
      preRegistrations: [{ serial: "S1", name: "Old name" }],
    });

    expect(preview.collections.groups).toMatchObject({
      comparable: true,
      inFile: 2,
      added: ["Sales"],
      removed: ["Old group"],
      changed: [],
      unchanged: 1,
    });
    expect(preview.collections.policies).toMatchObject({
      added: [],
      removed: [],
      changed: ["Baseline"],
    });
    expect(preview.collections.applications).toMatchObject({
      added: [],
      removed: [],
      changed: ["Slack (apple)"],
    });
    expect(preview.collections.preRegistrations).toMatchObject({
      added: ["S2"],
      removed: [],
      changed: ["S1"],
    });
    expect(preview.profile.changes).toEqual([
      { label: "Display name", from: "Acme Old", to: "Acme New" },
    ]);
    expect(preview.applicationsWithoutFiles).toBe(1);
    expect(preview.totals.deviceAssignments).toBe(1);
  });

  it("counts a policy whose configuration changes when the kind count is unchanged", () => {
    const preview = previewTenantRestore(bundle, {
      organizationId: "org-1",
      policies: [
        {
          name: "Baseline",
          notes: "new note",
          enabled: true,
          configurationCount: 1,
        },
      ],
      policyConfigurationChanges: ["baseline"],
    });

    expect(preview.collections.policies).toMatchObject({
      changed: ["Baseline"],
    });
  });

  it("warns only for uploaded application files that this tenant cannot reuse", () => {
    const applications = [
      {
        key: "a1",
        name: "Slack",
        platform: "apple" as const,
        source: "upload" as const,
        groupKeys: [],
        r2Key: "a/org-1/slack/package",
      },
      {
        key: "a2",
        name: "Printer",
        platform: "win" as const,
        source: "manifest" as const,
        groupKeys: [],
        installers: [
          {
            platform: "win" as const,
            source: "upload" as const,
            r2Key: "a/org-1/printer/installer",
          },
        ],
      },
    ];

    const reused = previewTenantRestore({ ...bundle, applications } as TenantExportEnvelope, {
      organizationId: "org-1",
    });
    expect(reused.applicationsWithoutFiles).toBe(0);

    const foreign = previewTenantRestore(
      {
        ...bundle,
        applications: [
          { ...applications[0], r2Key: "a/org-2/slack/package" },
          {
            ...applications[1],
            installers: [
              {
                platform: "win" as const,
                source: "upload" as const,
                r2Key: "a/org-2/printer/installer",
              },
            ],
          },
        ],
      } as TenantExportEnvelope,
      { organizationId: "org-1" },
    );
    expect(foreign.applicationsWithoutFiles).toBe(2);

    const missingInstaller = previewTenantRestore(
      {
        ...bundle,
        applications: [
          {
            key: "a3",
            name: "Missing",
            platform: "win" as const,
            source: "manifest" as const,
            groupKeys: [],
            installers: [{ platform: "win" as const, source: "upload" as const }],
          },
        ],
      } as TenantExportEnvelope,
      { organizationId: "org-1" },
    );
    expect(missingInstaller.applicationsWithoutFiles).toBe(1);
  });

  it("does not report a same-tenant uploaded application as changed just because list rows omit r2Key", () => {
    const preview = previewTenantRestore(
      {
        ...bundle,
        applications: [
          {
            key: "a1",
            name: "Slack",
            platform: "apple",
            source: "upload",
            groupKeys: [],
            r2Key: "a/org-1/slack/package",
            installers: [
              {
                platform: "apple",
                source: "upload",
                bundleId: "com.slack",
                version: "1.0",
                fileName: "Slack.pkg",
                sha256: "abc",
                priority: 1,
                r2Key: "a/org-1/slack/installer",
              },
              {
                platform: "apple",
                source: "manifest",
                bundleId: "com.slack",
                version: "1.0",
                manifestUrl: "https://example.test/manifest.plist",
                priority: 0,
              },
            ],
          },
        ],
      } as TenantExportEnvelope,
      {
        organizationId: "org-1",
        applications: [
          {
            name: "Slack",
            platform: "apple",
            source: "upload",
            installers: [
              // List rows are preference-sorted and never carry r2Key.
              {
                platform: "apple",
                source: "manifest",
                bundleId: "com.slack",
                version: "1.0",
                manifestUrl: "https://example.test/manifest.plist",
                priority: 0,
              },
              {
                platform: "apple",
                source: "upload",
                bundleId: "com.slack",
                version: "1.0",
                fileName: "Slack.pkg",
                sha256: "abc",
                priority: 1,
              },
            ],
          },
        ],
      },
    );

    expect(preview.applicationsWithoutFiles).toBe(0);
    expect(preview.collections.applications).toMatchObject({
      added: [],
      removed: [],
      changed: [],
      unchanged: 1,
    });
  });

  it("keeps same-name applications on different platforms separate", () => {
    const preview = previewTenantRestore(
      {
        ...bundle,
        applications: [
          {
            key: "a1",
            name: "Same",
            platform: "apple",
            source: "store",
            groupKeys: [],
          },
          {
            key: "a2",
            name: "Same",
            platform: "win",
            source: "manifest",
            groupKeys: [],
          },
        ],
      } as TenantExportEnvelope,
      {
        organizationId: "org-1",
        applications: [
          { name: "Same", platform: "apple", source: "store" },
          { name: "Same", platform: "win", source: "upload" },
        ],
      },
    );

    expect(preview.collections.applications).toMatchObject({
      inFile: 2,
      added: [],
      removed: [],
      changed: ["Same (win)"],
      unchanged: 1,
    });
  });

  it("keeps counts but skips the name diff when the current collection cannot be read", () => {
    const preview = previewTenantRestore(bundle);

    expect(preview.collections.groups).toMatchObject({
      comparable: false,
      inFile: 2,
      added: ["All devices", "Sales"],
      removed: [],
      changed: [],
    });
    expect(preview.profile).toEqual({ comparable: false, changes: [] });
    // Without the tenant id, uploaded-file ownership cannot be decided.
    expect(preview.applicationsWithoutFiles).toBeNull();
  });

  it("does not report a change when summary fields are equal", () => {
    const preview = previewTenantRestore(
      {
        ...bundle,
        groups: [{ key: "g1", name: "All devices", notes: null, policyKeys: [] }],
        policies: [],
        applications: [],
        preRegistrations: [],
        deviceAssignments: [],
      },
      {
        groups: [{ name: "All devices", notes: null, kind: "manual" }],
        policies: [],
        applications: [],
        preRegistrations: [],
        profile: { name: "Acme", slug: "acme", displayName: "Acme New" },
      },
    );

    expect(preview.collections.groups).toMatchObject({
      changed: [],
      unchanged: 1,
    });
    expect(preview.profile.changes).toEqual([]);
  });
});
