import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

const source = (file: string) => readFileSync(join(import.meta.dirname, file), "utf8");

const between = (contents: string, start: string, end: string) => {
  const from = contents.indexOf(start);
  const to = contents.indexOf(end, from + start.length);

  expect(from, `Missing ${start}`).toBeGreaterThanOrEqual(0);
  expect(to, `Missing ${end}`).toBeGreaterThan(from);

  return contents.slice(from, to);
};

describe("policy import placement", () => {
  it("keeps Import out of the policies list header", () => {
    const page = source("index.tsx");
    const header = between(page, 'title="Policies"', "<MdmTable");

    // The list header is reserved for creating a policy; import is a rarer
    // action and lives in the editor flow instead.
    expect(header).toContain("newPolicy");
    expect(header).not.toContain("importPolicy");
  });

  it("still offers import from the empty policies list", () => {
    const page = source("index.tsx");
    const empty = between(page, 'title="No policies"', "columns={[");

    expect(empty).toContain("importPolicy");
  });

  it("links the new-policy page to the import flow", () => {
    const page = source("new.tsx");

    expect(page).toContain("routes.tenant(params.tenantId).importPolicy()");
    expect(page).toContain("Import it from a file");
  });

  it("keeps Import off the policy overview page", () => {
    const page = source("[policyId]/index.tsx");
    const header = between(page, "<PageHeader", "<PolicyViewTabs");

    // Slice the header so a route-helper import link cannot slip past a
    // literal-string assertion.
    expect(header).toContain("Sync");
    expect(header).not.toContain("importPolicy");
    expect(header).not.toContain("/policies/import");
    expect(page).not.toContain("importPolicy");
  });

  it("links the policy editor to the import route only for writers", () => {
    const editor = source("../../../../../components/mdm/editor.tsx");
    const nav = between(editor, "<EditorNav", "/>");

    expect(editor).toContain("Import configurations");
    expect(editor).toContain("<Show when={props.importHref}>");
    expect(nav).toMatch(
      /importHref=\{\s*writable\(\)\s*\?\s*routes\.tenant\([^)]*\)\.importPolicy\([^)]*\)\s*:\s*undefined\s*\}/,
    );
  });
});

describe("policy list footer", () => {
  it("pluralises policy as policies", async () => {
    const { policyLoadLabel } = await import("./index");

    expect(policyLoadLabel(1, 1)).toBe("1 of 1 policy loaded");
    expect(policyLoadLabel(1, 2)).toBe("1 of 2 policies loaded");
    expect(policyLoadLabel(50, 120)).toBe("50 of 120 policies loaded");
    expect(policyLoadLabel(0, 0)).toBe("0 of 0 policies loaded");
  });
});

describe("policy updated timestamp", () => {
  it("keeps the row to relative time and reveals absolute forms on a time card", () => {
    const page = source("index.tsx");
    const updated = between(page, 'id: "updated"', 'id: "created"');

    expect(updated).toContain("<TimeHoverCard");
    expect(updated).toContain('label="Updated"');
    expect(updated).toContain("value={row.updatedAt}");
    // The old cell stacked a formatted date under every relative time.
    expect(updated).not.toContain("formatDate(row.updatedAt)");
  });
});
