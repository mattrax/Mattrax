import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

const source = (file: string) => readFileSync(join(import.meta.dirname, file), "utf8");

const between = (contents: string, start: string, end: string) => {
  const from = contents.indexOf(start);
  const to = contents.indexOf(end, from + start.length);

  expect(from, `Missing ${start}`).toBeGreaterThanOrEqual(0);
  expect(to, `Missing ${end}`).toBeGreaterThan(from);

  return contents.slice(from, to);
};

const devicesHeader = (contents: string) => between(contents, "<PageHeader", "<QueryError");

const usersHeader = (contents: string) =>
  between(contents, "<PageHeader", "<MdmPersistentColumnsTable");

describe("table view header buttons", () => {
  it("keeps bulk import and export out of the Devices masthead", () => {
    const devices = source("devices/index.tsx");
    const header = devicesHeader(devices);

    expect(header).not.toContain("Import CSV");
    expect(header).not.toContain("Export CSV");
    expect(header).toContain('settingsTab("enrollment")');
    expect(header).toContain("Enroll device");

    // Export lives in settings now, not on the table page.
    expect(devices).not.toContain("/devices/export");
  });

  it("keeps directory administration out of the Users masthead and copy", () => {
    const users = source("users/index.tsx");
    const header = usersHeader(users);
    const descriptions = [...users.matchAll(/description="([^"]*)"/g)].map((match) => match[1]);

    expect(header).not.toContain("Directory sync");
    expect(header).toContain("directory providers");
    expect(header).not.toMatch(/Entra ID|Google Workspace|SCIM|Microsoft/i);
    expect(descriptions.join(" ")).not.toMatch(/Entra ID|Google Workspace|SCIM|Microsoft/i);

    // The empty state still offers a path into directory setup.
    expect(users).toContain("Set up directory sync");
    expect(users).toContain("routes.tenant(params.tenantId).settingsDirectory()");
  });

  it("keeps device import and export reachable from settings", () => {
    const enrollment = source("settings/enrollment.tsx");
    const attributes = source("settings/attributes.tsx");

    expect(enrollment).toContain("/devices?import=1");
    expect(attributes).toContain("enterprise.exportDevicesDownload(params.tenantId)");
    expect(attributes).not.toContain('params.tenantId ?? ""');
    expect(attributes).toContain('title="Import and export device CSVs"');
    expect(attributes).toContain("Dismiss");
  });

  it("keeps directory sync reachable from identity settings", () => {
    const identity = source("settings/identity.tsx");
    const directory = source("settings/identity/directory.tsx");

    expect(identity).toContain('{ id: "directory", label: "Directory sync" }');
    expect(directory).toContain("export default function DirectorySyncPage");
  });
});
