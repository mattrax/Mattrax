import { readFileSync } from "node:fs";
import { join } from "node:path";
import { createComponent } from "solid-js";
import { renderToString } from "@solidjs/web";
import { describe, expect, it } from "vitest";
import { SIDEBAR_SECTION_IDS } from "@mattrax/enterprise-domain/client";
import { DashboardContentGate, navSectionIds } from "./app-shell";

const source = (file: string) => readFileSync(join(import.meta.dirname, file), "utf8");

describe("sidebar edit controls", () => {
  const shell = readFileSync(join(import.meta.dirname, "app-shell.tsx"), "utf8");

  it("expands the rail before entering edit mode", () => {
    expect(shell).toContain("if (next && sidebarCollapsed()) toggleSidebar();");
  });

  it("renders keyboard move controls alongside pin", () => {
    expect(shell).toContain("aria-label={`Move ${item.label} up`}");
    expect(shell).toContain("aria-label={`Move ${item.label} down`}");
    expect(shell).toContain("onMoveItem={moveSidebarItemByStep}");
  });
});

describe("sidebar section ids", () => {
  it("matches the domain list used to validate saved layouts", () => {
    expect(navSectionIds("tenant")).toEqual([...SIDEBAR_SECTION_IDS]);
  });
});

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
    const rows = shell.match(/<IdentityRow/g) ?? [];

    // Exactly four call sites: the tenant switcher trigger, a tenant option, the
    // account row and the account menu header. A fifth hand-rolled lockup would
    // drift from the shared gap and text column.
    expect(rows).toHaveLength(4);
    expect(shell).toContain("media={mark()}");
    expect(shell).toContain("media={avatar()}");
    // The trigger must fill the row, or the trailing chevron sits next to the
    // name instead of on the row's right edge.
    expect(shell).toContain('class="w-full"\n            media={mark()}');
    expect(shell).toContain("label={tenant.name}");
  });

  it("aligns the sidebar account row with the navigation rows", () => {
    const shell = source("app-shell.tsx");

    // Same px-2 inset as SidebarLink and the tenant switcher; a bare full-width
    // row put the avatar on the panel edge.
    expect(shell).toContain("group flex h-10 w-full items-center rounded-md px-2 text-left");
    expect(shell).toContain('"h-8 w-full rounded-md px-2 hover:bg-hover"');
    // Every footer row shares the rail's 10px container + 8px row inset.
    expect(shell).toContain('"shrink-0 px-2.5 py-2"');
    expect(shell).toContain('"group mb-1 flex items-center rounded-md px-2 text-left"');
  });

  it("server-renders a loading frame before page content mounts", () => {
    const Page = () => "server child";

    for (const hydrated of [false, true]) {
      const html = renderToString(() =>
        createComponent(DashboardContentGate, {
          server: true,
          hydrated,
          children: createComponent(Page, {}),
        }),
      );

      // The shell gates page children on hydration to protect their controls,
      // so the fallback must reach the SSR document; otherwise main is empty
      // until the bundle hydrates.
      expect(html).toContain("Loading page…");
      expect(html).not.toContain("server child");
    }
  });

  it("renders the loading frame until hydration finishes", () => {
    const Page = () => "client child";
    const html = renderToString(() =>
      createComponent(DashboardContentGate, {
        server: false,
        hydrated: false,
        children: createComponent(Page, {}),
      }),
    );

    expect(html).toContain("Loading page…");
    expect(html).not.toContain("client child");
  });

  it("renders page children once hydrated", () => {
    const Page = () => "hydrated child";
    const html = renderToString(() =>
      createComponent(DashboardContentGate, {
        server: false,
        hydrated: true,
        children: createComponent(Page, {}),
      }),
    );

    expect(html).toContain("hydrated child");
    expect(html).not.toContain("Loading page…");
  });

  it("uses the shared identity row for the account menu header", () => {
    const dropdown = source("user-dropdown.tsx");

    expect(dropdown).toContain("<IdentityRow");
    expect(dropdown).toContain("subtitle={user().email ?? undefined}");
    // The account name is a label, not a section heading.
    expect(dropdown).not.toContain("<DropdownMenuLabel");
  });
});
