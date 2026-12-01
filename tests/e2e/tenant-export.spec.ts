import { readFile } from "node:fs/promises";
import { expect, test } from "@playwright/test";
import {
  bootstrapFreshTenant,
  bootstrapTenant,
  confirmStepUp,
  gotoHydrated,
  stepUpGrant,
} from "./helpers";

test.describe("tenant export and import", () => {
  test("downloads a bundle and imports it as a new tenant", async ({ page }) => {
    const tenant = await bootstrapTenant(page, "Bundle Tenant");
    const origin = new URL(page.url()).origin;
    await gotoHydrated(page, `/t/${tenant.id}/settings/migration/export`);

    /**
     * Exports are durable jobs: the start request returns an id, the job runs
     * in the background, and the finished bundle is downloaded from the job's
     * artifact endpoint. Poll exactly as the page's `pollTenantJob` does.
     */
    const exportBundle = async (query: string) => {
      const started = await page.request.get(`/api/v1/tenants/${tenant.id}/export${query}`);
      expect(started.ok()).toBe(true);
      expect(started.headers()["cache-control"]).toBe("no-store");

      const job: { jobId: string; kind: string; status: string } = await started.json();
      expect(job.kind).toBe("export");
      expect(job.status).toBe("queued");

      let finished: { status: string; lastError: string | null; hasArtifact: boolean } | undefined;
      await expect
        .poll(
          async () => {
            const response = await page.request.get(
              `/api/v1/tenants/${tenant.id}/jobs/${job.jobId}`,
            );

            if (!response.ok()) return undefined;

            finished = await response.json();

            return finished?.status;
          },
          { timeout: 60_000 },
        )
        .toBe("succeeded");

      expect(finished?.lastError).toBeNull();
      expect(finished?.hasArtifact).toBe(true);

      const artifact = await page.request.get(
        `/api/v1/tenants/${tenant.id}/jobs/${job.jobId}/download`,
      );
      expect(artifact.ok()).toBe(true);
      expect(artifact.headers()["cache-control"]).toBe("private, no-store");
      expect(artifact.headers()["content-disposition"]).toContain("attachment");
      expect(artifact.headers()["content-disposition"]).toMatch(
        /filename="tenant-.+-\d{4}-\d{2}-\d{2}\.json"/,
      );

      const body: { version: number; tenant: { slug: string }; auditLog?: Array<unknown> } =
        await artifact.json();

      return { body };
    };

    const exported = await exportBundle("");
    expect(exported.body.version).toBe(1);
    expect(exported.body.tenant.slug).toBe(tenant.slug);

    const withAudit = await exportBundle("?includeAudit=true");
    expect(Array.isArray(withAudit.body.auditLog)).toBe(true);

    const downloadPromise = page.waitForEvent("download");
    await page.getByRole("button", { name: "Export tenant" }).click();
    const download = await downloadPromise;
    expect(download.suggestedFilename()).toMatch(/^tenant-.+-\d{4}-\d{2}-\d{2}\.json$/);

    const path = await download.path();
    expect(path).not.toBeNull();

    const bundle: {
      version: number;
      tenant: { name: string; slug: string };
    } = JSON.parse(await readFile(path, "utf8"));

    expect(bundle.version).toBe(1);
    expect(bundle.tenant.slug).toBe(tenant.slug);

    const rejected = await page.request.post("/api/v1/tenants/import", {
      data: { ...bundle, version: 2 },
      headers: {
        origin,
        "x-effect-auth-csrf": "1",
      },
    });

    expect(rejected.status()).toBe(400);

    await page.getByRole("button", { name: "Import tenant" }).click();
    const dialog = page.getByRole("dialog");
    await expect(dialog.getByText("Import a tenant bundle")).toBeVisible();

    await page.getByLabel("Tenant bundle file").setInputFiles({
      name: "tenant-bundle.json",
      mimeType: "application/json",
      buffer: Buffer.from(JSON.stringify(bundle)),
    });
    await expect(dialog.getByText(bundle.tenant.name)).toBeVisible();
    await dialog.getByRole("button", { name: "Import tenant" }).click();

    await expect(dialog.getByText(new RegExp(`^Imported ${tenant.slug}-2$`))).toBeVisible();
    await dialog.getByRole("button", { name: "Open imported tenant" }).click();
    await expect(page).toHaveURL(/\/t\/[^/]+\/settings$/);
    await expect(page.getByRole("heading", { name: "General", exact: true })).toBeVisible();
  });

  test("forwards the old General #restore anchor to the export tab", async ({ page }) => {
    const tenant = await bootstrapTenant(page, "Restore Anchor");
    await gotoHydrated(page, `/t/${tenant.slug}/settings#restore`);

    await expect(page).toHaveURL(
      new RegExp(`/t/${tenant.slug}/settings/migration/export#restore$`),
    );
    await expect(page.getByRole("heading", { name: "Migration", exact: true })).toBeVisible();

    // The redirect is only useful if the import section actually reaches the
    // top of the settings scrollport, not merely the URL.
    await expect
      .poll(() =>
        page.evaluate(() => {
          const section = document.getElementById("restore");
          const pane = section?.closest(".settings-sections");

          if (!section || !pane) return null;

          return Math.round(section.getBoundingClientRect().top - pane.getBoundingClientRect().top);
        }),
      )
      .toBeLessThan(160);
  });
});

test.describe("tenant backups", () => {
  test("runs a manual backup, lists it and downloads an authenticated bundle", async ({ page }) => {
    const tenant = await bootstrapFreshTenant(page, "Backup Tenant");
    await gotoHydrated(page, `/t/${tenant.id}/settings/backups`);
    await expect(page.getByText("Tenant backups")).toBeVisible();

    await page.getByRole("button", { name: "Back up now" }).click();
    await expect(page.getByText(/Last backup:/)).toBeVisible({ timeout: 30_000 });

    let succeeded: { id: string } | undefined;
    await expect
      .poll(
        async () => {
          const response = await page.request.get(`/api/v1/tenants/${tenant.id}/backups`);

          if (!response.ok()) return undefined;

          const body: {
            backups: Array<{ id: string; status: string; trigger: string }>;
          } = await response.json();

          succeeded = body.backups.find(
            (run) => run.status === "succeeded" && run.trigger === "manual",
          );

          return succeeded?.id;
        },
        { timeout: 30_000 },
      )
      .toBeTruthy();

    const grant = await stepUpGrant(page, "backup-download");

    const download = await page.request.get(
      `/api/v1/tenants/${tenant.id}/backups/${succeeded!.id}/download`,
      { headers: { "x-mattrax-step-up": grant } },
    );

    expect(download.ok()).toBe(true);
    expect(download.headers()["cache-control"]).toBe("no-store");
    expect(download.headers()["content-disposition"]).toContain("attachment");
    const bundleText = await download.text();
    const bundle: { version: number; tenant: { slug: string } } = JSON.parse(bundleText);
    expect(bundle.version).toBe(1);
    expect(bundle.tenant.slug).toBe(tenant.slug);

    // Restore is upload-only: choose the downloaded file, review the diff,
    // type the slug and confirm. This fixture has no uploaded applications, so
    // the missing-file warning must stay hidden.
    await gotoHydrated(page, `/t/${tenant.id}/settings/backups`);
    await page.getByRole("button", { name: "Restore from file" }).click();
    const dialog = page.getByRole("dialog");
    await page.getByLabel("Backup file").setInputFiles({
      name: "tenant-backup.json",
      mimeType: "application/json",
      buffer: Buffer.from(bundleText),
    });
    await expect(dialog.getByText("replaced verbatim from the file")).toBeVisible();
    await expect(dialog.getByText(/needs? their files re-uploaded/)).toHaveCount(0);
    await dialog.getByPlaceholder(tenant.slug).fill(tenant.slug);
    await dialog.getByRole("button", { name: "Restore tenant" }).click();
    await confirmStepUp(page);
    await expect(dialog.getByText("Tenant restored")).toBeVisible({ timeout: 30_000 });
  });
});
