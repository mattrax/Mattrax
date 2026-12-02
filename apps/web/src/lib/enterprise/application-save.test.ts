import { describe, expect, it } from "vitest";
import { GroupId } from "@mattrax/crypto";
import { applicationMetadataPatch, buildApplicationSaveRequest } from "./application-save";
import type { ApplicationSaveDraft } from "./application-save";

const draft = (overrides: Partial<ApplicationSaveDraft> = {}): ApplicationSaveDraft => ({
  name: "Pages",
  notes: null,
  selfServiceDescription: null,
  removeOnUnassign: false,
  expectedUpdatedAt: "2026-01-01T00:00:00.000Z",
  installers: [],
  groups: [],
  userGroups: [],
  devices: [],
  ...overrides,
});

describe("application editor save request", () => {
  it("diffs the end-user description separately from the internal notes", () => {
    const current = {
      name: "Pages",
      notes: "Internal",
      selfServiceDescription: "Old public copy",
      removeOnUnassign: false,
      installers: [],
    };
    const patch = applicationMetadataPatch(current as never, {
      name: "Pages",
      notes: "Internal",
      selfServiceDescription: "New public copy",
      removeOnUnassign: false,
      installers: [],
    });

    expect(patch).toEqual({ selfServiceDescription: "New public copy" });
  });

  it("puts metadata, installers and assignments in one body", () => {
    const body = buildApplicationSaveRequest(
      draft({
        metadataPatch: {
          name: "Pages 2",
          installers: [{ platform: "apple", source: "store", bundleId: "com.apple.Pages" }],
        },
        assignmentPatch: { assign: { groups: [GroupId.fromParam("group-1")] } },
      }),
    );

    expect(body).toEqual({
      name: "Pages 2",
      installers: [{ platform: "apple", source: "store", bundleId: "com.apple.Pages" }],
      assignments: { assign: { groups: [GroupId.fromParam("group-1")] } },
      expectedUpdatedAt: "2026-01-01T00:00:00.000Z",
    });
  });

  it("keeps a metadata-only save free of assignment fields", () => {
    const body = buildApplicationSaveRequest(draft({ metadataPatch: { name: "Pages 2" } }));

    expect(body).toEqual({
      name: "Pages 2",
      expectedUpdatedAt: "2026-01-01T00:00:00.000Z",
    });
    expect("assignments" in body).toBe(false);
  });

  it("sends assignments without inventing metadata", () => {
    const body = buildApplicationSaveRequest(
      draft({
        assignmentPatch: { unassign: { groups: [GroupId.fromParam("group-1")] } },
      }),
    );

    expect(body).toEqual({
      assignments: { unassign: { groups: [GroupId.fromParam("group-1")] } },
      expectedUpdatedAt: "2026-01-01T00:00:00.000Z",
    });
  });
});
