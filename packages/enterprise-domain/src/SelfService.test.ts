import { describe, expect, it } from "vitest";
import {
  emptySelfServiceSettings,
  normaliseSelfServiceCategory,
  SELF_SERVICE_CATEGORY_MAX_LENGTH,
  SELF_SERVICE_DEFAULT_CATEGORY,
  SELF_SERVICE_LINK_MAX,
  selfServiceLinkProblem,
  selfServiceSettingsProblem,
  selfServiceCategoryOrder,
  selfServiceItemPublishable,
  selectSelfServiceDirectoryMatch,
  normaliseSelfServiceSlug,
  SELF_SERVICE_URL_MAX_LENGTH,
} from "./SelfService.js";

describe("self-service categories", () => {
  it("collapses whitespace and falls back to the default bucket", () => {
    expect(normaliseSelfServiceCategory("  Browsers  ")).toBe("Browsers");
    expect(normaliseSelfServiceCategory("Repairs   and   fixes")).toBe("Repairs and fixes");
    expect(normaliseSelfServiceCategory(null)).toBe(SELF_SERVICE_DEFAULT_CATEGORY);
    expect(normaliseSelfServiceCategory(" ")).toBe(SELF_SERVICE_DEFAULT_CATEGORY);
    expect(normaliseSelfServiceCategory("x".repeat(80))).toHaveLength(
      SELF_SERVICE_CATEGORY_MAX_LENGTH,
    );
  });

  it("orders named categories alphabetically and puts Other last", () => {
    expect(selfServiceCategoryOrder(["Other", "Utilities", "Browsers", "Utilities"])).toEqual([
      "Browsers",
      "Utilities",
      "Other",
    ]);
  });
});

describe("self-service bookmarks", () => {
  const link = (overrides: Partial<{ id: string; label: string; url: string }> = {}) => ({
    id: "vpn",
    label: "VPN",
    url: "https://help.example.test/vpn",
    ...overrides,
  });

  it("accepts HTTPS and loopback HTTP only", () => {
    expect(selfServiceLinkProblem(link())).toBeNull();
    expect(selfServiceLinkProblem(link({ url: "http://localhost:3000/help" }))).toBeNull();
    expect(selfServiceLinkProblem(link({ url: "http://example.test/help" }))).not.toBeNull();
    expect(selfServiceLinkProblem(link({ url: "ftp://example.test/help" }))).not.toBeNull();
    expect(selfServiceLinkProblem(link({ url: "not a url" }))).not.toBeNull();
    expect(selfServiceLinkProblem(link({ label: "  " }))).not.toBeNull();
  });
});

describe("self-service settings", () => {
  it("accepts an empty portal", () => {
    expect(selfServiceSettingsProblem(emptySelfServiceSettings())).toBeNull();
  });

  it("requires an HTTPS or mailto support link", () => {
    expect(
      selfServiceSettingsProblem({
        ...emptySelfServiceSettings(),
        supportUrl: "https://help.example.test",
      }),
    ).toBeNull();
    expect(
      selfServiceSettingsProblem({
        ...emptySelfServiceSettings(),
        supportUrl: "mailto:it@example.test",
      }),
    ).toBeNull();
    expect(
      selfServiceSettingsProblem({
        ...emptySelfServiceSettings(),
        supportUrl: "http://help.example.test",
      }),
    ).not.toBeNull();
  });

  it("rejects duplicate and excessive bookmarks", () => {
    expect(
      selfServiceSettingsProblem({
        ...emptySelfServiceSettings(),
        links: [
          { id: "a", label: "A", url: "https://example.test/a" },
          { id: "a", label: "B", url: "https://example.test/b" },
        ],
      }),
    ).toContain("once");

    expect(
      selfServiceSettingsProblem({
        ...emptySelfServiceSettings(),
        links: Array.from({ length: SELF_SERVICE_LINK_MAX + 1 }, (_, index) => ({
          id: `link-${index}`,
          label: `Link ${index}`,
          url: "https://example.test",
        })),
      }),
    ).toContain("At most");
  });
});

describe("publishing", () => {
  it("requires the tenant feature and at least one assignment", () => {
    expect(
      selfServiceItemPublishable({
        selfService: true,
        assignedDeviceCount: 1,
        featureEnabled: true,
      }),
    ).toEqual({ eligible: true });
    expect(
      selfServiceItemPublishable({
        selfService: true,
        assignedDeviceCount: 0,
        featureEnabled: true,
      }).reason,
    ).toContain("Assign this item");
    expect(
      selfServiceItemPublishable({
        selfService: true,
        assignedDeviceCount: 1,
        featureEnabled: false,
      }).reason,
    ).toContain("disabled");
  });
});

describe("directory identity resolution", () => {
  const person = (id: string, source: string, disabled = false) => ({
    id,
    email: `${id}@example.test`,
    source,
    disabled,
  });

  it("prefers Entra, then SCIM, then Google, then a manual row", () => {
    const rows = [person("manual", "manual"), person("google", "google"), person("entra", "entra")];

    expect(selectSelfServiceDirectoryMatch(rows)).toEqual({
      kind: "matched",
      user: person("entra", "entra"),
    });
    expect(selectSelfServiceDirectoryMatch(rows.slice(0, 2))).toMatchObject({
      kind: "matched",
      user: { id: "google" },
    });
    expect(selectSelfServiceDirectoryMatch([person("manual", "manual")])).toMatchObject({
      kind: "matched",
      user: { id: "manual" },
    });
  });

  it("fails closed when the strongest source matches different people", () => {
    expect(
      selectSelfServiceDirectoryMatch([person("one", "entra"), person("two", "entra")]),
    ).toEqual({ kind: "ambiguous" });
  });

  it("never picks a person when their row is disabled", () => {
    expect(selectSelfServiceDirectoryMatch([person("off", "entra", true)])).toEqual({
      kind: "disabled",
    });
  });

  it("reports no match without inventing one", () => {
    expect(selectSelfServiceDirectoryMatch([])).toEqual({ kind: "not_found" });
  });
});

describe("self-service slug", () => {
  it("normalises the published URL value and rejects unsafe spellings", () => {
    expect(normaliseSelfServiceSlug("  Acme  ")).toBe("acme");
    expect(normaliseSelfServiceSlug("acme-labs")).toBe("acme-labs");
    expect(normaliseSelfServiceSlug("")).toBeUndefined();
    expect(normaliseSelfServiceSlug("../acme")).toBeUndefined();
    expect(normaliseSelfServiceSlug("acme/labs")).toBeUndefined();
    expect(normaliseSelfServiceSlug("-acme")).toBeUndefined();
    expect(normaliseSelfServiceSlug("a".repeat(64))).toBeUndefined();
  });
});

describe("self-service settings limits", () => {
  it("rejects copy that would not fit the stored columns", () => {
    expect(
      selfServiceSettingsProblem({
        ...emptySelfServiceSettings(),
        supportUrl: `https://example.test/${"a".repeat(300)}`,
      }),
    ).toContain("at most 255");

    expect(
      selfServiceSettingsProblem({
        ...emptySelfServiceSettings(),
        links: [
          {
            id: "long",
            label: "Long",
            url: `https://example.test/${"a".repeat(SELF_SERVICE_URL_MAX_LENGTH)}`,
          },
        ],
      }),
    ).toContain("at most");
  });
});
