import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

const source = (file: string) => readFileSync(join(import.meta.dirname, file), "utf8");

const mutationSource = (contents: string, start: string, end: string) => {
  const from = contents.indexOf(start);
  const to = contents.indexOf(end, from + start.length);

  expect(from, `Missing ${start}`).toBeGreaterThanOrEqual(0);
  expect(to, `Missing ${end}`).toBeGreaterThan(from);

  return contents.slice(from, to);
};

describe("settings UI contracts", () => {
  it("persistently labels the attribute CSV file input", () => {
    const attributes = source("attributes.tsx");

    expect(attributes).toMatch(
      /<label[^>]+for="attribute-csv-file"[^>]*>\s*Import device values CSV\s*<\/label>/,
    );
    expect(attributes).toMatch(/<input[^>]+id="attribute-csv-file"[^>]+type="file"/);
  });

  it("keeps attribute save and import failures on their inline error surfaces", () => {
    const attributes = source("attributes.tsx");
    const save = mutationSource(
      attributes,
      "const save = useMutation",
      "const remove = useMutation",
    );
    const importValues = mutationSource(
      attributes,
      "const importValues = useMutation",
      "const readCsvFile",
    );

    expect(save).toContain("meta: { inlineError: true }");
    expect(importValues).toContain("meta: { inlineError: true }");
  });

  it("sends backup storage to the Backups settings tab from both manage links", () => {
    const storage = source("storage.tsx");
    const manage = mutationSource(storage, "const manageHref", "const categories");

    expect(manage).toContain('if (id === "backups") return `${base()}/settings/backups`;');
    // Both the category rows and the largest-objects table route through manageHref.
    expect(storage).toContain("href={manageHref(category.id)}");
    expect(storage).toContain("href={manageHref(object.category)}");
  });

  it("leaves Approvals and Audit log with only the shared page heading", () => {
    const approvals = source("approvals.tsx");
    const audit = source("audit.tsx");

    expect(approvals).not.toContain("<PageHeader");
    expect(approvals).not.toContain('title="Approvals"');
    expect(audit).not.toContain('title="Audit log"');
  });

  it("places the masthead in the same grid column as the settings content", () => {
    const layout = source("../settings.tsx");
    const masthead = layout.slice(
      layout.indexOf('data-slot="settings-masthead"'),
      layout.indexOf('data-slot="settings-navigation"'),
    );
    const navigation = layout.slice(
      layout.indexOf('data-slot="settings-navigation"'),
      layout.indexOf('data-slot="settings-content"'),
    );
    const content = layout.slice(layout.indexOf('data-slot="settings-content"'));

    // Grid tracks are declared as custom properties and consumed through
    // custom-property utilities, so they are no longer literal arbitrary
    // values in the class list.
    expect(layout).toContain('"--settings-cols": "minmax(0, 1fr)"');
    expect(layout).toContain('"--settings-rows": "auto auto minmax(0, 1fr)"');
    expect(layout).toContain('"--settings-xl-cols": "248px minmax(0, 1fr)"');
    expect(layout).toContain('"--settings-xl-rows": "auto minmax(0, 1fr)"');
    expect(layout).toContain("grid-cols-(--settings-cols)");
    expect(layout).toContain("grid-rows-(--settings-rows)");
    expect(layout).toContain("xl:grid-cols-(--settings-xl-cols)");
    expect(layout).toContain("xl:grid-rows-(--settings-xl-rows)");

    // Small screens stack masthead, nav and content in the single column.
    expect(masthead).toContain("row-start-1");
    expect(navigation).toContain("row-start-2");
    expect(content).toContain("row-start-3");

    // At xl the rail owns column 1 across both rows, while the masthead and
    // content share column 2 — the same layout contract as the old grid areas.
    expect(navigation).toContain("xl:col-start-1");
    expect(navigation).toContain("xl:row-start-1");
    expect(navigation).toContain("xl:row-span-2");
    expect(masthead).toContain("xl:col-start-2");
    expect(masthead).toContain("xl:row-start-1");
    expect(content).toContain("xl:col-start-2");
    expect(content).toContain("xl:row-start-2");
  });

  it("restores backups only from an uploaded file", () => {
    const backups = source("backups.tsx");

    expect(backups).not.toContain("enterprise.restoreTenantBackup(");
    expect(backups).toContain("enterprise.restoreTenantBackupFromUpload(");
    expect(backups).toContain("enterprise.previewTenantBackupRestore(");
    expect(backups).toContain('aria-label="Backup file"');
    expect(backups).toContain("previewTenantRestore(");
    expect(backups).toContain("replaced verbatim from the file");
    // A stored run offers Download, Pin and Delete only.
    expect(backups).not.toContain(">Restore</Button>");
    expect(backups).not.toContain("Restore this backup?");
  });

  it("keeps restore file and request failures on inline error surfaces", () => {
    const backups = source("backups.tsx");

    expect(backups).toContain("setRestoreError(error)");
    expect(backups).toContain("<ErrorText error={restoreError()}");
    expect(backups).toContain("<ErrorText error={backupActionError()}");
  });

  it("keeps the backups page description short", () => {
    const backups = source("backups.tsx");

    expect(backups).not.toContain("Downloads are authenticated and go through the API");
    expect(backups).not.toContain("Runs older than the configured retention window");
  });

  it("keeps management provider mutations on inline error surfaces", () => {
    const management = source("management.tsx");
    const names = [
      "connectAndroid",
      "syncAndroid",
      "disconnectAndroid",
      "setAndroidProvisioning",
      "toggleAndroid",
      "uploadAbm",
      "syncAbm",
      "deleteAbm",
      "uploadVpp",
      "syncVpp",
      "deleteVpp",
      "importAutopilot",
      "syncAutopilot",
      "deleteAutopilotDevice",
      "saveAutopilotProfile",
      "assignAutopilotProfile",
      "upload",
    ];

    for (const name of names) {
      const index = management.indexOf(`const ${name} = useMutation`);
      expect(index, `Missing ${name}`).toBeGreaterThanOrEqual(0);
      expect(management.slice(index, index + 160)).toContain("meta: { inlineError: true }");
    }
  });

  it("keeps billing portal and checkout failures on their inline surface", () => {
    const billing = source("billing.tsx");

    for (const name of ["portal", "checkout"]) {
      const index = billing.indexOf(`const ${name} = useMutation`);
      expect(index, `Missing ${name}`).toBeGreaterThanOrEqual(0);
      expect(billing.slice(index, index + 160)).toContain("meta: { inlineError: true }");
    }
  });

  it("drops the How billing works section from billing settings", () => {
    const billing = source("billing.tsx");

    expect(billing).not.toContain("How billing works");
    expect(billing).not.toContain("Review storage usage");
    expect(billing).not.toContain("UNLIMITED_PLAN_NOTICE");
  });
});
