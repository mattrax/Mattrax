import { describe, expect, it } from "vitest";
import { parseAndroidDiscovery } from "../../scripts/catalog-sync/android.ts";
import { parseWindowsCatalog } from "../../scripts/catalog-sync/windows.ts";

describe("Windows catalogue release shapes", () => {
  it("decodes generated settings and categories", () => {
    const parsed = parseWindowsCatalog(
      [
        {
          "@odata.type": "#microsoft.graph.windows10GeneralConfiguration",
          name: "AllowCortana",
          displayName: "Allow Cortana",
          baseUri: "./Vendor/MSFT/Policy/Config/Experience/AllowCortana",
          options: [{ itemId: "0", displayName: "Block" }],
          infoUrls: ["https://learn.microsoft.com/"],
        },
      ],
      [{ id: "experience", displayName: "Experience" }],
    );

    expect(parsed.settings[0]).toMatchObject({ name: "AllowCortana" });
    expect(parsed.categories[0]).toEqual({ id: "experience", displayName: "Experience" });
  });

  it("rejects a category without an id", () => {
    expect(() => parseWindowsCatalog([], [{ displayName: "Experience" }])).toThrow(
      /categories.json does not match the Settings Catalog shape/,
    );
  });

  it("rejects malformed setting fields instead of casting the array", () => {
    expect(() => parseWindowsCatalog([{ options: "not-an-array" }], [])).toThrow(
      /settings.json does not match the Settings Catalog shape/,
    );
  });
});

describe("Android discovery document shape", () => {
  it("decodes nested schema references", () => {
    const discovery = parseAndroidDiscovery({
      revision: "20261101",
      schemas: {
        Policy: {
          type: "object",
          properties: {
            camera: { $ref: "CameraPolicy" },
            name: { type: "string", enum: ["one", "two"] },
          },
        },
        CameraPolicy: { type: "string" },
      },
    });

    expect(discovery.schemas?.Policy?.properties?.camera).toEqual({ $ref: "CameraPolicy" });
  });

  it("rejects a non-record schemas map", () => {
    expect(() => parseAndroidDiscovery({ schemas: "not-a-record" })).toThrow(
      /invalid discovery document/,
    );
  });

  it("rejects a nested property that is not a schema", () => {
    expect(() =>
      parseAndroidDiscovery({ schemas: { Policy: { properties: { camera: 42 } } } }),
    ).toThrow(/invalid discovery document/);
  });
});
