import { describe, expect, it } from "vite-plus/test";
import { renderTemplate } from "./templates";
import type { TemplateId } from "./templates";

describe("tenant email templates", () => {
  it("escapes tenant-chosen names and origins in the HTML", () => {
    const rendered = renderTemplate(
      "login_code",
      { code: "123456" },
      { tenantName: `<a href="https://evil.test">Pay now</a>`, serverOrigin: "https://x.test/<img>", hosted: false },
    )!;
    expect(rendered.html).not.toContain("<a href=\"https://evil.test\"");
    expect(rendered.html).not.toContain("<img>");
    expect(rendered.html).toContain("&lt;a href=&quot;https://evil.test&quot;&gt;Pay now&lt;/a&gt;");
  });
});

// Mattrax Cloud renders these templates itself in crates/api-backend/src/mail/templates.rs
// and sends them through SES. Both sides check these fixtures, so a template change here
// fails the Rust tests until it is ported. Run `pnpm --filter @mattrax/landing test -u`
// to update them.
const HOSTED_CASES: ReadonlyArray<{ readonly template: TemplateId; readonly params: unknown; readonly tenantName: string; readonly serverOrigin: string }> = [
  { template: "login_code", params: { code: "AB12-CD34" }, tenantName: `Acme <Corp> & "Sons" 'Ltd'`, serverOrigin: "https://manage.mattrax.app" },
  { template: "cloud_device_limit", params: { active_devices: 7 }, tenantName: "Acme", serverOrigin: "http://localhost:9005" },
  { template: "apns_certificate_expiring", params: { expires_at: 1_798_761_600 }, tenantName: "Acme", serverOrigin: "https://manage.mattrax.app/" },
];

describe("Mattrax Cloud email fixtures", () => {
  for (const { template, params, tenantName, serverOrigin } of HOSTED_CASES) {
    it(`matches the committed ${template} fixture`, async () => {
      const rendered = renderTemplate(template, params, { tenantName, serverOrigin, hosted: true })!;
      const fixture = {
        template_id: template,
        params,
        tenant_name: tenantName,
        server_origin: serverOrigin,
        from: `${rendered.from.name} <${rendered.from.address}>`,
        subject: rendered.subject,
        text: rendered.text,
        html: rendered.html,
      };
      await expect(JSON.stringify(fixture, null, 2) + "\n").toMatchFileSnapshot(
        `../../../../crates/api-backend/tests/fixtures/email/${template}.json`,
      );
    });
  }
});