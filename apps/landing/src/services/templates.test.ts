import { describe, expect, it } from "vite-plus/test";
import { renderTemplate } from "./templates";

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