import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

const source = (file: string) => readFileSync(join(import.meta.dirname, file), "utf8");

/** The masthead ends at the first self-closing tag after its opening tag. */
const pageHeader = (contents: string) => {
  const start = contents.indexOf("<PageHeader");

  expect(start, "Missing <PageHeader").toBeGreaterThanOrEqual(0);

  const end = contents.indexOf("/>", start);

  expect(end, "Unterminated <PageHeader>").toBeGreaterThan(start);

  return contents.slice(start, end + 2);
};

describe("table view header buttons", () => {
  it("keeps bulk import and export out of the Devices masthead", () => {
    const devices = source("devices/index.tsx");
    const header = pageHeader(devices);

    expect(header).not.toContain("Import CSV");
    expect(header).not.toContain("Export CSV");
    expect(header).toContain('settingsTab("enrollment")');
    expect(header).toContain("Enroll device");

    // Export lives in settings now, not on the table page.
    expect(devices).not.toContain("/devices/export");
  });

  it("keeps directory administration out of the Users masthead and copy", () => {
    const users = source("users/index.tsx");
    const header = pageHeader(users);
    const descriptions = [...users.matchAll(/description="([^"]*)"/g)].map((match) => match[1]);

    expect(header).not.toContain("Directory sync");
    expect(descriptions.join(" ")).toContain("directory provider");
    expect(descriptions.join(" ")).not.toMatch(/Entra ID|Google Workspace|SCIM|Microsoft/i);
  });

  it("keeps device import and export reachable from settings", () => {
    const enrollment = source("settings/enrollment.tsx");
    const attributes = source("settings/attributes.tsx");

    expect(enrollment).toContain("/devices?import=1");
    expect(attributes).toContain("/devices/export");
    expect(attributes).toContain("Export devices");
  });

  it("keeps directory sync reachable from identity settings", () => {
    const identity = source("settings/identity.tsx");
    const directory = source("settings/identity/directory.tsx");

    expect(identity).toContain('{ id: "directory", label: "Directory sync" }');
    expect(directory).toContain("export default function DirectorySyncPage");
  });
});
