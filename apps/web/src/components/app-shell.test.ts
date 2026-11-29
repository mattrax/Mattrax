import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

const source = (file: string) => readFileSync(join(import.meta.dirname, file), "utf8");

describe("dashboard shell chrome", () => {
  it("styles the topbar search as a surface control, not the primary action", () => {
    const shell = source("app-shell.tsx");
    const search = shell.slice(
      shell.indexOf("function SearchButton"),
      shell.indexOf("function HelpMenu"),
    );

    // The default Button variant is the near-black primary action, which
    // inverts to a white block in dark mode.
    expect(search).toContain('variant="outline"');
    expect(search).toContain("text-muted-foreground");
  });

  it("shares one identity lockup across the chrome", () => {
    const shell = source("app-shell.tsx");

    // Tenant switcher, account row, account menu header and the tenant list
    // all go through the primitive, so the mark/name gap cannot drift.
    expect(shell.match(/<IdentityRow/g)?.length ?? 0).toBeGreaterThanOrEqual(2);
    expect(shell).toContain("media={mark()}");
    expect(shell).toContain("media={avatar()}");
  });

  it("aligns the sidebar account row with the navigation rows", () => {
    const shell = source("app-shell.tsx");

    // Same px-2 inset as SidebarLink and the tenant switcher; a bare full-width
    // row put the avatar on the panel edge.
    expect(shell).toContain("group flex h-10 w-full items-center rounded-md px-2 text-left");
    expect(shell).toContain('"h-8 w-full rounded-md px-2 hover:bg-hover"');
  });

  it("uses the shared identity row for the account menu header", () => {
    const dropdown = source("user-dropdown.tsx");

    expect(dropdown).toContain("<IdentityRow");
    expect(dropdown).toContain("subtitle={user().email ?? undefined}");
    // The account name is a label, not a section heading.
    expect(dropdown).not.toContain("<DropdownMenuLabel");
  });
});
