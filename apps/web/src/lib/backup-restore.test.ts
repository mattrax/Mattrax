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
      changed: ["Slack"],
    });
    expect(preview.collections.preRegistrations).toMatchObject({
      added: ["S2"],
      removed: [],
      changed: ["S1"],
    });
    expect(preview.profile.changes).toEqual([
      { label: "Display name", from: "Acme Old", to: "Acme New" },
    ]);
    expect(preview.uploadedApplications).toBe(1);
    expect(preview.totals.deviceAssignments).toBe(1);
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
