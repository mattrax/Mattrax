import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

const read = (file: string) => readFileSync(join(import.meta.dirname, file), "utf8");

describe("scope-tag assignment failures on create forms", () => {
  const forms = [
    {
      file: "groups/new.tsx",
      title: "Group created without scope tags",
      recovery: "group page",
    },
    {
      file: "policies/new.tsx",
      title: "Policy created without scope tags",
      recovery: "policy page",
    },
    {
      file: "applications/new.tsx",
      title: "Application created without scope tags",
      recovery: "application page",
    },
    {
      file: "dashboards/index.tsx",
      title: "Dashboard created without scope tags",
      recovery: "dashboard settings",
    },
    {
      file: "scripts/new.tsx",
      title: "Script created without scope tags",
      recovery: "script page",
    },
  ];

  for (const form of forms) {
    it(`reports a failed tag assignment from ${form.file}`, () => {
      const page = read(form.file);

      expect(page).toContain("meta: { inlineError: true }");
      expect(page).toContain(form.title);
      expect(page).toContain("errorMessage(");
      expect(page).toContain("raisedFailure(error)");
      expect(page).toContain(form.recovery);
      // The old empty catch silently created a tenant-wide resource.
      expect(page).not.toMatch(/catch\s*\{\s*\/\/ The resource exists/);
    });
  }

  it("shows the real scope-tag read failure with a retry", () => {
    const picker = read("../../../../components/scope-tags/scope-tag-select.tsx");

    expect(picker).toContain("errorPresentation(raisedFailure(tags.error))");
    expect(picker).toContain("loadFailure().message");
    expect(picker).toContain("tags.refetch()");
  });
});
