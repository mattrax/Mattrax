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
    const empty = page.slice(page.indexOf('title="No policies"'));

    expect(empty).toContain("importPolicy");
  });

  it("links the new-policy page to the import flow", () => {
    const page = source("new.tsx");

    expect(page).toContain("importPolicy()");
    expect(page).toContain("Import it from a file");
  });

  it("keeps Import off the policy overview page", () => {
    const page = source("[policyId]/index.tsx");

    expect(page).not.toContain("/policies/import?policy=");
  });

  it("links the policy editor to the import route", () => {
    const editor = source("../../../../../components/mdm/editor.tsx");

    expect(editor).toContain("Import configurations");
    expect(editor).toContain("/policies/import?policy=");
  });
});
