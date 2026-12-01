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
  it("keeps enrollment readiness on each platform row", () => {
    const enrollment = source("enrollment.tsx");

    // The platform switch, readiness and its one next action live together.
    expect(enrollment).toContain("status={appleStatus()}");
    expect(enrollment).toContain("status={windowsStatus()}");
    expect(enrollment).toContain("status={androidStatus()}");
    expect(enrollment).toContain('label: "Set up push notifications"');
    expect(enrollment).toContain('label: "Finish Android setup"');
    // The separate readiness panel and duplicated callouts are gone.
    expect(enrollment).not.toContain('title="Platform readiness"');
    expect(enrollment).not.toContain("<Callout");
  });

  it("puts the SCEP identity behind an advanced disclosure", () => {
    const enrollment = source("enrollment.tsx");

    expect(enrollment).toContain('title="Advanced"');
    expect(enrollment).toContain("<summary");
    expect(enrollment).toContain("SCEP identity");
  });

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

  it("gives the settings masthead and content the same gutter", () => {
    const layout = source("../settings.tsx");
    const masthead = layout.slice(
      layout.indexOf('data-slot="settings-masthead"'),
      layout.indexOf('data-slot="settings-navigation"'),
    );
    const content = layout.slice(
      layout.indexOf('data-slot="settings-content"'),
      layout.indexOf("<Loading", layout.indexOf('data-slot="settings-content"')),
    );

    // The title must sit on the same vertical edge as the tab band and the
    // section body; differing gutters read as a broken sub-bar.
    for (const gutter of ["px-4", "sm:px-6", "xl:px-8"]) {
      expect(masthead).toContain(gutter);
      expect(content).toContain(gutter);
    }

    expect(masthead).not.toContain("xl:px-12");
    expect(masthead).not.toContain("sm:px-10");
  });

  it("cancels exactly the content pane's padding in the section tab band", () => {
    const tabs = readFileSync(
      join(import.meta.dirname, "../../../../../components/settings/section-tabs.tsx"),
      "utf8",
    );

    // A band that over-cancels rides up into the masthead description. The top
    // padding is only the pane's when the band is first, so the cancellation
    // uses the `first:` variant and cannot overlap a notice above it.
    expect(tabs).toContain("first:-mt-3");
    expect(tabs).toContain("sm:first:-mt-4");
    expect(tabs).toContain("xl:first:-mt-4");
    expect(tabs).not.toContain("-mt-5");
    expect(tabs).not.toContain("xl:-mt-7");
  });

  it("redirects the old Legal address to About", async () => {
    // Document requests get a real 302 from the file router's GET handler
    // before the settings layout renders, keeping the query string.
    const { GET } = await import("./legal");
    const response = GET({
      request: new Request("https://mattrax.test/t/acme/settings/legal?view=1"),
    });

    expect(response.status).toBe(302);
    expect(response.headers.get("location")).toBe(
      "https://mattrax.test/t/acme/settings/about?view=1",
    );

    // Client-side navigation issues no HTTP request; the page forwards on mount.
    expect(source("legal.tsx")).toContain("replace: true");
  });

  it("gives About its own icon instead of reusing Approvals'", () => {
    const layout = source("../settings.tsx");

    expect(layout).toContain("about: Info");
    expect(layout).toContain("approvals: ShieldCheck");
  });

  it("keeps the licence inventory collapsed on the About page", () => {
    const about = source("about.tsx");

    expect(about).toContain(`{noticesOpen() ? "Hide" : "Show"} open-source licences`);
    expect(about).toContain("const [noticesOpen, setNoticesOpen] = createSignal(false)");
    // The inventory loads on the first expand; a disabled query held the
    // settings pane open, so the page drives the request itself.
    expect(about).toContain("const setNotices = (open: boolean)");
    expect(about).toContain("void loadLicences()");
    expect(about).toContain("https://github.com/oscartbeaumont/mattraxe");
    expect(about).toContain("DEPLOYMENT_ID");
    expect(about).toContain("/api/version");
  });

  it("shows the self-hosted update block only outside the hosted product", () => {
    const about = source("about.tsx");

    // Both the latest-version row and the whole check block are gated; the
    // version row itself stays visible on every deployment.
    expect(about).toContain("Show when={!isCloudDeployment()}");
    expect(about).toContain("Latest version");
    expect(about).toContain("Mattrax Server version");
    expect(about).toContain('initialData: SERVER_VERSION');
    expect(about).toContain("loadDeploymentUpdate");
  });

  it("gives the update check an accessible, inline state", () => {
    const about = source("about.tsx");

    expect(about).toContain('role="status"');
    expect(about).toContain('aria-live="polite"');
    expect(about).toContain("Check for updates");
    expect(about).toContain("checkForUpdates.isPending");
    expect(about).toContain("checkForUpdates.mutate()");
    expect(about).toContain("ErrorText error={checkForUpdates.error ?? deploymentUpdate.error}");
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

  it("drops the duplicated section heading from general settings", () => {
    const general = source("index.tsx");

    // The settings masthead already says "General"; the panel starts with the
    // first field instead of repeating a "Tenant profile" title.
    expect(general).not.toContain(`title="Tenant profile"`);
    expect(general).not.toContain(
      "The identifiers, name and branding shown across the dashboard and enrollment pages.",
    );
  });

  it("summarises the delete flow as a short, scannable list", () => {
    const general = source("index.tsx");

    expect(general).toContain("Permanently removes this tenant and everything in it:");
    expect(general).toContain(">Devices</strong>");
    expect(general).toContain(">Billing</strong>");
    expect(general).toContain(">Files and backups</strong>");
    expect(general).not.toContain(
      "Enrolled devices are sent their platform's unenroll request, the billing",
    );
  });

  it("requires the tenant name, not the slug, and offers click-to-copy", () => {
    const general = source("index.tsx");

    expect(general).toContain("const tenantName = () => tenant.data?.name");
    expect(general).toContain("deleteTenantConfirmationMatches");
    expect(general).toContain("disabled={!deleteConfirmMatches() || del.isPending}");
    expect(general).toContain('<CopyValue value={tenantName()} label="tenant name" />');
    expect(general).toContain('for="delete-tenant-confirm"');
    expect(general).toContain('id="delete-tenant-confirm"');
    expect(general).toMatch(/Only a tenant with one\s+administrator can be deleted/);
    expect(general).toContain("placeholder={tenantName()}");
    expect(general).not.toContain("placeholder={tenant.data?.slug}");
    expect(general).not.toContain("Type the tenant slug");
  });

  it("uploads a tenant logo image through the supported branding data URL", () => {
    const general = source("index.tsx");

    expect(general).toContain("readLogoDataUrl");
    expect(general).toContain("LOGO_UPLOAD_MAX_BYTES");
    expect(general).toContain('accept="image/png,image/jpeg,image/gif,image/webp,image/svg+xml"');
    expect(general).toContain("Upload image");
    expect(general).toContain("Uploaded image");
    expect(general).toContain("logoIsUploaded");
    expect(general).toContain("Current tenant logo");
  });

  it("moves the invitation form into a dialog and keeps the administrators list primary", () => {
    const administrators = source("administrators.tsx");

    expect(administrators).not.toContain(`title="Invite an administrator"`);
    expect(administrators).toContain("<DialogTitle>Invite an administrator</DialogTitle>");
    expect(administrators).toContain('id="invite-administrator-form"');
    expect(administrators).toContain('form="invite-administrator-form"');
    expect(administrators).toContain('title="Current administrators"');
    expect(administrators).toContain("Invite administrator");
  });

  it("offers ownership transfer as a row action instead of its own panel", () => {
    const administrators = source("administrators.tsx");
    const row = readFileSync(
      join(import.meta.dirname, "../../../../../components/settings/administrator-row.tsx"),
      "utf8",
    );

    expect(administrators).not.toContain(`title="Ownership transfer"`);
    expect(administrators).toContain("canTransferOwnership={canTransferOwnership(account)}");
    expect(administrators).toContain("setTransferConfirm(true)");
    expect(administrators).toContain("Ownership transfer pending");
    expect(row).toContain("Make owner");
    expect(row).toContain("the owner");
  });

  it("groups the administrator checkbox and identity together in a full-width row", () => {
    const administrators = source("administrators.tsx");
    const row = readFileSync(
      join(import.meta.dirname, "../../../../../components/settings/administrator-row.tsx"),
      "utf8",
    );

    expect(administrators).not.toContain('class="grid gap-5 xl:grid-cols-2"');
    expect(row).toContain("flex min-w-0 flex-1 items-start gap-3 sm:items-center");
    expect(row).toContain("mt-1 shrink-0 sm:mt-0");
  });
});
