import { describe, expect, it } from "vite-plus/test";
import { CLOUD_URL, renderGenesisConfig } from "~/lib/genesis/genesis";

const ID = "01J00000000000000000000000";

describe("renderGenesisConfig", () => {
  it("puts the tenant's identity first in the tenant block and keeps every exported line", () => {
    const exported = "# header\ntenant:\n  name: Acme\n  access: []\npolicies: {}\n";
    const rendered = renderGenesisConfig(exported, ID, "https://mdm.example.com");
    expect(rendered).toBe(
      `# header\ntenant:\n  id: ${ID}\n  server: "https://mdm.example.com"\n  name: Acme\n  access: []\npolicies: {}\n`,
    );
  });

  it("leaves the server out on Mattrax Cloud", () => {
    expect(renderGenesisConfig("tenant:\n  name: Acme\n", ID, CLOUD_URL)).toBe(
      `tenant:\n  id: ${ID}\n  name: Acme\n`,
    );
  });

  it("refuses an export without a tenant block or that already names the tenant", () => {
    expect(renderGenesisConfig("policies: {}\n", ID, CLOUD_URL)).toBeNull();
    expect(renderGenesisConfig("tenant:\n  id: other\n", ID, CLOUD_URL)).toBeNull();
    expect(renderGenesisConfig("tenant:\n  server: x\n", ID, CLOUD_URL)).toBeNull();
  });
});
