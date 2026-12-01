import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

const source = (file: string) => readFileSync(join(import.meta.dirname, file), "utf8");

/** Slice the JSX <Input> that contains `marker` so assertions stay local. */
const inputAfter = (contents: string, marker: string) => {
  const markerAt = contents.indexOf(marker);

  expect(markerAt, `Missing ${marker}`).toBeGreaterThanOrEqual(0);

  const open = contents.lastIndexOf("<Input", markerAt);
  const close = contents.indexOf("/>", markerAt);

  expect(open, `Missing <Input> before ${marker}`).toBeGreaterThanOrEqual(0);
  expect(close, `Missing /> after ${marker}`).toBeGreaterThan(markerAt);

  return contents.slice(open, close + 2);
};

/**
 * The magnifier and shortcut hint are absolutely positioned inside the field,
 * so the input owns their space. Without the padding the placeholder runs
 * underneath the glyph. Keep these classes aligned with the overlays in each
 * file: left-2.5 with a size-3.5 icon needs pl-8; a right-1.5 hint or button
 * needs pr-12; a right-2.5 icon needs pr-8.
 */
describe("search input padding", () => {
  it("keeps the shared table search clear of its icon and shortcut hint", () => {
    const table = inputAfter(source("entity-table.tsx"), 'aria-label="Search table"');

    expect(table).toContain("pl-8");
    // The Cmd/Ctrl+F hint is hidden below sm, so its padding is sm-only too.
    expect(table).toContain("sm:pr-12");
  });

  it("pads the merge dialog's directory search past its magnifier", () => {
    const merge = inputAfter(
      source("merge-users.tsx"),
      'aria-label="Search directory people to merge"',
    );

    expect(merge).toContain("pl-8");
  });

  it("pads the policy designer search on both sides", () => {
    const designer = inputAfter(source("policy-designer.tsx"), 'placeholder="Search settings…"');

    expect(designer).toContain("pl-8");
    // The clear button only appears once a query exists, but reserving its
    // space up front keeps the text from shifting on the first keystroke.
    expect(designer).toContain("pr-12");
  });

  it("pads the dashboards search past its trailing magnifier", () => {
    const dashboards = inputAfter(
      source("../../routes/(dashboard)/t/[tenantId]/dashboards/index.tsx"),
      'aria-label="Search dashboards"',
    );

    expect(dashboards).toContain("pr-8");
  });

  it("pads the audit search past its trailing magnifier", () => {
    const audit = inputAfter(
      source("../../routes/(dashboard)/t/[tenantId]/settings/audit.tsx"),
      'aria-label="Search audit events"',
    );

    expect(audit).toContain("pr-8");
  });
});
