import { useIsRouting, useLocation } from "@solidjs/router";
import { useQuery } from "@tanstack/solid-query";
import {
  createEffect,
  createMemo,
  createSignal,
  Errored,
  For,
  Loading,
  onCleanup,
  onSettled,
  Show,
  untrack,
} from "solid-js";
import type { JSX } from "@solidjs/web";
import {
  Avatar,
  Button,
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
  IdentityRow,
  Kbd,
  Separator,
  Sheet,
  SheetContent,
  SheetDescription,
  SheetHeader,
  SheetTitle,
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@mattrax/ui";
import {
  Activity,
  BookOpen,
  Building2,
  ChevronDown,
  ChevronUp,
  ChevronsUpDown,
  CommandIcon,
  HelpCircle,
  LayoutDashboard,
  LogOut,
  Menu,
  MessageSquare,
  MonitorSmartphone,
  GripVertical,
  Package,
  PanelLeftClose,
  PanelLeftOpen,
  PanelRight,
  Pin,
  Plus,
  RefreshCw,
  RotateCcw,
  Search as SearchIcon,
  Settings,
  ShieldAlert,
  ShieldCheck,
  SlidersHorizontal,
  Sparkles,
  Star,
  User,
  UsersRound,
} from "~/components/ui/app-icons";
import { enterpriseQueries, meQueryOptions } from "~/lib/enterprise/queries";
import {
  EMPTY_SIDEBAR_PREFERENCE,
  applySidebarDrag,
  configureSidebarPreference,
  dashboardIdFromToken,
  hydrateSidebarPreference,
  isSidebarDashboardToken,
  isSidebarSectionToken,
  migrateLegacyPinnedDashboards,
  moveSidebarTokenByStep,
  pinnedDashboardsFor as pinnedDashboardMetaFor,
  rememberSidebarPreference,
  resolveSidebarLayout,
  saveSidebarPreference,
  sectionIdFromToken,
  sidebarPreferenceFor,
} from "~/lib/sidebar-preference";
import type { Permission } from "@mattrax/enterprise-domain/client";
import { routes } from "~/lib/routes";
import { supportUrl } from "~/lib/support-config-store";
import { resolveLandingTenant } from "~/lib/tenant";
import { announce, announcementText, Toaster } from "~/components/toast";
import { firstReadableSettingsTab } from "~/lib/settings-permissions";
import { tenantRoleName, useCan } from "~/lib/permissions";
import { settingsTabById } from "~/components/settings/settings-tabs";
import { cn } from "~/lib/utils";
import { isHydrated } from "~/lib/query-client";
import { pendingDeployment, reloadForDeployment } from "~/lib/skew-protection";
import { getRequestEvent, isServer } from "@solidjs/web";
import { installTheme } from "~/lib/theme";
import { setCrossTabTenant } from "~/lib/cross-tab-sync";
import BrandLogo from "~/components/brand-logo";
import DashboardIcon from "~/components/dashboard/dashboard-icon";
import { ErrorPanel } from "~/components/error-boundary";
import { IndeterminateBar, LoadingState, Skeleton } from "@mattrax/ui";
import {
  edgeSwipeAxis,
  edgeSwipeOpensSidebar,
  isEdgeSwipeBlockedTarget,
  isEdgeSwipeStart,
} from "~/lib/edge-swipe";

type NavGroup = "tenant" | "pinned";

type NavItem = {
  id: string;
  /** Stable drag/pin identity, independent of where the item is rendered. */
  token: string;
  label: string;
  href: string;
  group: NavGroup;
  icon: (props: { class?: string }) => JSX.Element;
  match: (path: string) => boolean;
  /** Permission the section needs to appear; absent means always visible. */
  permission?: Permission;
};

const NAV_GROUPS: ReadonlyArray<{ id: NavGroup; label: string }> = [
  { id: "tenant", label: "Tenant" },
  { id: "pinned", label: "Pinned" },
];

/** Read account data only after success so a held /me cannot suspend the shell. */
const settledQueryData = <T,>(query: {
  readonly isSuccess: boolean;
  readonly data: T | undefined;
}): T | undefined => (query.isSuccess ? query.data : undefined);

const LAST_TENANT_KEY = "mattrax:last-tenant";
const SIDEBAR_COLLAPSED_KEY = "mattrax:sidebar-collapsed";

function initials(name: string | undefined | null) {
  if (!name) return "?";
  const parts = name.trim().split(/\s+/);

  if (parts.length >= 2) return (parts[0][0] + parts[1][0]).toUpperCase();

  return parts[0]?.[0]?.toUpperCase() ?? "?";
}

function tenantInitials(name: string) {
  return name
    .split(/\s+/)
    .slice(0, 2)
    .map((part) => part[0]?.toUpperCase() ?? "")
    .join("");
}

/** The tenant most recently used on this device, so unscoped pages still
 * have somewhere to go without guessing from the server's order. */
export function readLastTenant(): string | undefined {
  if (typeof localStorage === "undefined") return undefined;

  return localStorage.getItem(LAST_TENANT_KEY) ?? undefined;
}

export function rememberTenant(id: string | undefined) {
  if (typeof localStorage === "undefined" || !id) return;
  localStorage.setItem(LAST_TENANT_KEY, id);
}

/**
 * The shell owns one polite status region. Actions elsewhere in the dashboard
 * (bulk delete, sync, unenroll, …) report their result through it so the
 * confirmation is spoken without adding another live region per page.
 *
 * `announce` and the visible toast surface live in `~/components/toast`; the
 * re-export keeps the original import path working.
 */
function TenantSwitcher(props: {
  activeId: string | undefined;
  userId: string | undefined;
  collapsed?: boolean;
  /** Navigation is owned by the persistent shell, not the disposable sheet. */
  onSwitchTenant: (id: string, slug: string | undefined) => void;
}) {
  const me = useQuery(() => meQueryOptions(props.userId));
  const active = () => settledQueryData(me)?.tenants.find((tenant) => tenant.id === props.activeId);
  const tenants = () => settledQueryData(me)?.tenants ?? [];
  const loading = () => me.isPending && !settledQueryData(me);

  /** The mark, shared by the expanded row and the collapsed trigger. */
  const mark = () => (
    <span
      aria-hidden="true"
      class={cn(
        "flex shrink-0 items-center justify-center rounded-sm bg-card font-semibold leading-none text-foreground/70 ring-1 ring-inset ring-border transition-colors group-hover:text-foreground",
        props.collapsed ? "size-6 text-xs" : "size-5 text-xs",
      )}
    >
      <Show
        when={active()?.logo}
        fallback={
          <Show when={active()} fallback={<Building2 class="size-3.5" />}>
            {(tenant) => tenantInitials(tenant().name)}
          </Show>
        }
      >
        {(logo) => <img src={logo()} alt="" class="size-full object-contain" />}
      </Show>
    </span>
  );

  return (
    <DropdownMenu placement="bottom-start">
      <DropdownMenuTrigger
        class={cn(
          "group flex min-w-0 items-center text-left transition-colors",
          props.collapsed
            ? "mx-auto h-9 w-10 justify-center rounded-md hover:bg-hover"
            : "h-8 w-full rounded-md px-2 hover:bg-hover",
        )}
        title={active() ? `Switch tenant: ${active()!.name}` : "Select tenant"}
      >
        {/* The name is composed from the visible content so assistive tech and
            the visible label stay in sync; the leading text states the action. */}
        <span class="sr-only">Switch tenant: </span>
        <Show
          when={!props.collapsed}
          fallback={
            <>
              {mark()}
              <span class="sr-only">
                <Show when={active()} fallback="Select tenant">
                  {(tenant) => tenant().name}
                </Show>
              </span>
            </>
          }
        >
          <IdentityRow
            class="w-full"
            media={mark()}
            labelClass="text-muted-foreground transition-colors group-hover:text-foreground group-data-[expanded]:text-foreground"
            label={
              <Show when={!loading()} fallback={<Skeleton class="my-0.5 h-2.5 w-24" />}>
                <Show when={active()} fallback="Select tenant">
                  {(tenant) => tenant().name}
                </Show>
              </Show>
            }
            trailing={<ChevronsUpDown class="size-3.5 shrink-0" />}
          />
        </Show>
      </DropdownMenuTrigger>

      {/* The mobile switcher lives inside the navigation sheet. Rendering the
          menu into the sheet keeps its items inside the modal: a menu portaled
          to the body is treated as an outside press, so the sheet closed on
          pointerdown and the item never received the click. */}
      <DropdownMenuContent
        class="max-h-128 w-68"
        container={
          typeof document === "undefined"
            ? undefined
            : (document.querySelector<HTMLElement>('[data-slot="dialog-content"]') ?? undefined)
        }
      >
        <DropdownMenuGroup>
          <Show
            when={tenants().length > 0}
            fallback={
              <div class="px-2.5 py-3 text-xs text-muted-foreground">
                You don't belong to a tenant yet.
              </div>
            }
          >
            <DropdownMenuRadioGroup
              value={props.activeId}
              onValueChange={(id) => {
                rememberTenant(id);
                const tenant = tenants().find((item) => item.id === id);

                // The switcher lives inside the navigation sheet on mobile and
                // is unmounted as soon as the sheet closes, which makes a
                // navigation issued from here disappear with it. Hand the
                // switch to the shell, which stays mounted across the close.
                props.onSwitchTenant(id, tenant?.slug);
              }}
            >
              <For each={tenants()}>
                {(tenant) => (
                  <DropdownMenuRadioItem
                    value={tenant.id}
                    indicator="check"
                    aria-current={props.activeId === tenant.id ? "true" : undefined}
                    class="h-10 cursor-pointer"
                  >
                    <IdentityRow
                      class="w-full"
                      media={
                        <span class="flex size-6 shrink-0 items-center justify-center overflow-hidden rounded-xs bg-surface text-xs font-semibold leading-none text-foreground/90 ring-1 ring-inset ring-border">
                          <Show when={tenant.logo} fallback={tenantInitials(tenant.name)}>
                            {(logo) => <img src={logo()} alt="" class="size-full object-contain" />}
                          </Show>
                        </span>
                      }
                      label={tenant.name}
                      subtitle={
                        <>
                          <span class="capitalize">{tenantRoleName(tenant) ?? tenant.role}</span>
                          <span class="px-1 text-subtle-foreground/40">·</span>
                          <span class="normal-case">{tenant.slug}</span>
                        </>
                      }
                    />
                  </DropdownMenuRadioItem>
                )}
              </For>
            </DropdownMenuRadioGroup>
          </Show>
        </DropdownMenuGroup>
        <DropdownMenuSeparator />
        <DropdownMenuItem as="a" href="/tenants/new" class="h-9">
          <span class="flex size-6 items-center justify-center rounded-xs border border-dashed border-border text-muted-foreground">
            <Plus class="size-3.5" />
          </span>
          Create tenant
        </DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

function SearchButton(props: { compact?: boolean }) {
  const open = () => window.dispatchEvent(new Event("mattrax:open-command-palette"));

  return (
    <>
      <Show when={props.compact}>
        <Button
          type="button"
          variant="outline"
          size="icon-sm"
          onClick={open}
          aria-label="Search"
          aria-keyshortcuts="Meta+K Control+K"
          class="sm:hidden"
        >
          <SearchIcon class="size-3.5" aria-hidden="true" />
        </Button>
      </Show>
      <Button
        type="button"
        variant="outline"
        onClick={open}
        aria-keyshortcuts="Meta+K Control+K"
        class={cn(
          "group flex h-7 w-49 items-center justify-start text-muted-foreground hover:text-foreground",
          props.compact && "hidden sm:inline-flex",
        )}
      >
        <SearchIcon class="size-3.5 shrink-0" aria-hidden="true" />
        <span class="sr-only">Search</span>
        <span class="hidden text-xs sm:inline" aria-hidden="true">
          Search
        </span>
        <Kbd class="ml-auto hidden sm:inline-flex" aria-hidden="true">
          ⌘K
        </Kbd>
      </Button>
    </>
  );
}

/**
 * The header's help destination. The docs are served from `/docs/` by both the
 * hosted Worker and the self-hosted image, and support is whatever the
 * deployment configured (`SUPPORT_URL`, falling back to mailto). Both links are
 * native anchors: `target="_self"` keeps the router from treating the docs as
 * an SPA route, so the static documentation document loads even when its chunk
 * has not been visited yet.
 */
function HelpMenu() {
  const support = () => supportUrl();
  const externalSupport = () => support().startsWith("http");

  return (
    <DropdownMenu placement="bottom-end">
      <DropdownMenuTrigger
        class="inline-flex size-7 items-center justify-center"
        aria-label="Help and documentation"
        title="Help and documentation"
      >
        <HelpCircle class="size-4" aria-hidden="true" />
        <span class="sr-only">Help and documentation</span>
      </DropdownMenuTrigger>
      <DropdownMenuContent class="w-58">
        <DropdownMenuItem as="a" role="menuitem" href="/docs/" target="_self">
          <BookOpen class="size-3.5" aria-hidden="true" />
          Documentation
        </DropdownMenuItem>
        <DropdownMenuItem
          as="a"
          role="menuitem"
          href={support()}
          target={externalSupport() ? "_blank" : undefined}
          rel={externalSupport() ? "noopener" : undefined}
        >
          <HelpCircle class="size-3.5" aria-hidden="true" />
          Support
        </DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

type ShellUser = {
  id?: string;
  name?: string | null;
  email?: string | null;
  image?: string | null;
  emailVerified?: boolean;
};

function UserMenu(props: {
  user: ShellUser | undefined;
  onSignOut: () => void | Promise<void>;
  variant?: "sidebar" | "bar";
  collapsed?: boolean;
}) {
  const user = () => props.user;
  const sidebar = () => props.variant !== "bar";
  const collapsed = () => sidebar() && props.collapsed === true;

  const avatar = () => (
    <Avatar size="sm" class="size-6">
      <Show
        when={user()?.image}
        fallback={<span aria-hidden="true">{initials(user()?.name)}</span>}
      >
        {(image) => <img src={image()} alt="" class="size-full object-cover" />}
      </Show>
    </Avatar>
  );

  return (
    <DropdownMenu placement={sidebar() ? "top-start" : "bottom-end"}>
      <DropdownMenuTrigger
        class={cn(
          "",
          sidebar()
            ? collapsed()
              ? "mx-auto flex size-9 items-center justify-center rounded-md transition-colors hover:bg-hover"
              : "group flex h-10 w-full items-center rounded-md px-2 text-left transition-colors hover:bg-hover"
            : "flex size-7 items-center justify-center overflow-hidden",
        )}
        title={user()?.name ?? "Account"}
      >
        <span class="sr-only">Account menu</span>
        <Show
          when={sidebar()}
          fallback={
            <Show
              when={user()?.image}
              fallback={<span aria-hidden="true">{initials(user()?.name)}</span>}
            >
              {(image) => <img src={image()} alt="" class="size-full object-cover" />}
            </Show>
          }
        >
          <Show when={!collapsed()} fallback={avatar()}>
            <IdentityRow
              class="w-full"
              aria-hidden="true"
              media={avatar()}
              label={user()?.name ?? "Account"}
              trailing={<ChevronsUpDown class="size-3.5 shrink-0" />}
            />
          </Show>
        </Show>
      </DropdownMenuTrigger>
      <DropdownMenuContent class="w-62">
        <DropdownMenuGroup>
          <div class="px-2 py-2">
            <IdentityRow
              media={avatar()}
              label={user()?.name ?? "Account"}
              subtitle={user()?.email ?? undefined}
            />
          </div>
        </DropdownMenuGroup>
        <DropdownMenuSeparator />
        <DropdownMenuItem as="a" role="menuitem" href={routes.account()}>
          <User class="size-3.5" />
          Account
        </DropdownMenuItem>
        <DropdownMenuItem as="a" role="menuitem" href="/docs/" target="_self">
          <BookOpen class="size-3.5" />
          Documentation
        </DropdownMenuItem>
        <DropdownMenuItem
          as="a"
          role="menuitem"
          href={supportUrl()}
          target={supportUrl().startsWith("http") ? "_blank" : undefined}
          rel={supportUrl().startsWith("http") ? "noopener" : undefined}
        >
          <HelpCircle class="size-3.5" />
          Support
        </DropdownMenuItem>
        <DropdownMenuItem
          as="a"
          role="menuitem"
          href="https://status.otbeaumont.me"
          target="_blank"
          rel="noopener"
        >
          <Activity class="size-3.5" />
          System status
        </DropdownMenuItem>
        <DropdownMenuSeparator />
        <DropdownMenuItem onSelect={() => props.onSignOut()}>
          <LogOut class="size-3.5" />
          Sign out
        </DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

function navFor(tenantId: string | undefined): NavItem[] {
  if (!tenantId) return [];
  const tenant = routes.tenant(tenantId);
  const base = tenant.overview();

  const item = (
    id: string,
    label: string,
    href: string,
    icon: NavItem["icon"],
    group: NavGroup,
    options: { exact?: boolean; permission?: Permission } = {},
  ): NavItem => ({
    id,
    token: `section:${id}`,
    label,
    href,
    icon,
    group,
    permission: options.permission,
    match: (value) => value === href || (!options.exact && value.startsWith(`${href}/`)),
  });

  // Overview is the tenant root; a prefix match would also match every child.
  return [
    item("overview", "Overview", base, LayoutDashboard, "tenant", {
      exact: true,
      permission: "tenant.read",
    }),
    item("dashboards", "Dashboards", tenant.dashboards(), PanelRight, "tenant", {
      permission: "dashboards.read",
    }),
    item("devices", "Devices", tenant.devices(), MonitorSmartphone, "tenant", {
      permission: "devices.read",
    }),
    item("users", "Users", tenant.users(), User, "tenant", {
      permission: "members.read",
    }),
    item("groups", "Groups", tenant.groups(), UsersRound, "tenant", {
      permission: "groups.read",
    }),
    item("policies", "Policies", tenant.policies(), ShieldCheck, "tenant", {
      permission: "policies.read",
    }),
    item("applications", "Applications", tenant.applications(), Package, "tenant", {
      permission: "applications.read",
    }),
    item("patch-management", "Patch management", tenant.patchPolicies(), RefreshCw, "tenant", {
      permission: "applications.read",
    }),
    item("scripts", "Scripts", tenant.scripts(), CommandIcon, "tenant", {
      permission: "scripts.read",
    }),
    item("self-service", "Self Service", tenant.selfService(), Sparkles, "tenant", {
      permission: "self_service.read",
    }),
    item(
      "restricted-software",
      "Restricted software",
      tenant.restrictedSoftware(),
      ShieldAlert,
      "tenant",
      { permission: "restricted_software.read" },
    ),
    item("security", "Endpoint security", tenant.security(), ShieldCheck, "tenant", {
      permission: "security.read",
    }),
  ];
}

/** The section ids `navFor` renders, in rail order. Exported for the drift test. */
export const navSectionIds = (tenantId: string): ReadonlyArray<string> =>
  navFor(tenantId).map((item) => item.id);

/**
 * Settings lives below the scrollable sections and directly above the account
 * row. It keeps the same permission gate as the old navigation entry; the shell
 * only renders it when at least one settings tab is readable.
 */
function settingsNavItem(tenantId: string, href: string): NavItem {
  const settings = routes.tenant(tenantId).settings();

  return {
    id: "settings",
    token: "section:settings",
    label: "Settings",
    href,
    group: "tenant",
    icon: Settings,
    // Any settings pane highlights the one footer entry, even when the link
    // lands on a later readable tab.
    match: (value) => value === settings || value.startsWith(`${settings}/`),
  };
}

function SidebarLink(props: {
  item: NavItem;
  active: boolean;
  collapsed?: boolean;
  editing?: boolean;
  onNavigate?: () => void;
}) {
  return (
    <a
      href={props.item.href}
      aria-current={props.active ? "page" : undefined}
      aria-disabled={props.editing ? "true" : undefined}
      onClick={(event) => {
        if (props.editing) {
          event.preventDefault();

          return;
        }

        props.onNavigate?.();
      }}
      class={cn(
        "group flex items-center rounded-md border text-xs leading-none outline-none transition-all duration-150 ease-swift focus-visible:border-ring focus-visible:ring-2 focus-visible:ring-ring/30",
        props.collapsed
          ? "mx-auto h-8 w-10 justify-center px-0"
          : cn("h-7 gap-2", props.editing ? "pl-2 pr-20" : "px-2 pr-8"),
        props.active
          ? "border-border bg-card font-medium text-foreground shadow-card"
          : "border-transparent text-muted-foreground hover:bg-hover hover:text-foreground",
      )}
      title={props.collapsed ? props.item.label : undefined}
    >
      <props.item.icon
        class={cn(
          "shrink-0 transition-colors duration-150 ease-swift",
          props.collapsed ? "size-4" : "size-3.5",
          props.active ? "text-foreground" : "text-subtle-foreground group-hover:text-foreground",
        )}
      />
      <span class={props.collapsed ? "sr-only" : "truncate"}>{props.item.label}</span>
    </a>
  );
}

function NavGroups(props: {
  items: NavItem[];
  path: string;
  label: string;
  collapsed?: boolean;
  editing?: boolean;
  draggingToken?: string;
  dropTarget?: { group: NavGroup; token?: string; position: "before" | "after" };
  onNavigate?: () => void;
  onDragStart?: (item: NavItem) => void;
  onDragEnd?: () => void;
  onDragOverItem?: (item: NavItem, position: "before" | "after") => void;
  onDragOverGroup?: (group: NavGroup) => void;
  onDropItem?: (item: NavItem, position: "before" | "after") => void;
  onDropGroup?: (group: NavGroup) => void;
  onTogglePin?: (item: NavItem) => void;
  onMoveItem?: (item: NavItem, direction: -1 | 1) => void;
}) {
  const grouped = (group: NavGroup) => props.items.filter((item) => item.group === group);

  // Each entry owns its own subtree; the deepest matching href wins when two
  // prefixes overlap. Settings is rendered separately in the footer.
  const activeId = createMemo(
    () =>
      props.items
        .filter((item) => item.match(props.path))
        .sort((a, b) => b.href.length - a.href.length)[0]?.id,
  );

  // Capture each render's row positions, then animate from the previous frame.
  // The API answer lands after the cached rail has painted, so the reorder is
  // the moment this matters. Geometry is only read in a microtask, never
  // during the render itself.
  let previousPositions = new Map<string, number>();
  let measured = false;
  let navElement: HTMLElement | undefined;
  createEffect(
    () => props.items.map((item) => item.id).join("|"),
    () => {
      if (isServer) return;

      queueMicrotask(() => {
        const nodes = navElement?.querySelectorAll<HTMLElement>("[data-sidebar-item]");

        if (!nodes) return;
        const next = new Map<string, number>();
        const reduced = window.matchMedia?.("(prefers-reduced-motion: reduce)").matches === true;

        for (const node of nodes) {
          const token = node.dataset.sidebarItem;

          if (!token) continue;
          const top = node.getBoundingClientRect().top;
          const before = previousPositions.get(token);

          if (measured && !reduced && before !== undefined && before !== top) {
            node.animate(
              [{ transform: `translateY(${before - top}px)` }, { transform: "translateY(0)" }],
              { duration: 180, easing: "cubic-bezier(0.2, 0.7, 0.2, 1)" },
            );
          }

          next.set(token, top);
        }

        previousPositions = next;
        measured = true;
      });
    },
  );

  return (
    <nav
      ref={(element) => {
        navElement = element;
      }}
      aria-label={props.label}
      class="flex flex-col gap-1"
    >
      <For each={NAV_GROUPS}>
        {(group) => {
          const items = () => grouped(group.id);

          return (
            <Show when={items().length > 0 || (props.editing && group.id === "pinned")}>
              <div
                class={cn(
                  props.collapsed
                    ? "mt-1 border-t border-border/70 pt-2 first:mt-0 first:border-0 first:pt-0"
                    : "pt-3 first:pt-1",
                  props.dropTarget?.group === group.id &&
                    !props.dropTarget.token &&
                    "rounded-md bg-hover/60",
                )}
                onDragOver={(event) => {
                  if (!props.editing) return;
                  event.preventDefault();
                  if (event.target === event.currentTarget) props.onDragOverGroup?.(group.id);
                }}
                onDrop={(event) => {
                  if (!props.editing) return;
                  event.preventDefault();
                  props.onDropGroup?.(group.id);
                }}
              >
                <Show when={!props.collapsed}>
                  <div class="label-caps px-2 pb-1.5">{group.label}</div>
                </Show>
                <Show when={props.editing && props.collapsed}>
                  <div class="mx-auto mb-1 h-px w-6 bg-border" aria-hidden="true" />
                </Show>
                <ul class={cn(props.collapsed ? "space-y-1" : "space-y-0.5")}>
                  <For each={items()}>
                    {(item) => {
                      const active = () => activeId() === item.id;
                      const targeted = () =>
                        props.dropTarget?.token === item.token &&
                        props.dropTarget.group === item.group;
                      const pinned = () => item.group === "pinned";

                      const siblings = () => grouped(item.group);
                      const position = () =>
                        siblings().findIndex((entry) => entry.token === item.token);

                      return (
                        // oxlint-disable-next-line jsx-a11y/no-noninteractive-element-interactions -- the row is a drag/drop target while editing; its controls carry keyboard actions.
                        <li
                          data-sidebar-item={item.token}
                          draggable={props.editing ? "true" : undefined}
                          class={cn(
                            "group/nav relative flex items-center rounded-md transition-colors",
                            props.draggingToken === item.token && "opacity-50",
                            targeted() &&
                              (props.dropTarget?.position === "after"
                                ? "before:absolute before:inset-x-1 before:-bottom-px before:h-0.5 before:bg-foreground"
                                : "before:absolute before:inset-x-1 before:-top-px before:h-0.5 before:bg-foreground"),
                          )}
                          onDragStart={(event) => {
                            if (!props.editing) return;
                            event.dataTransfer?.setData("text/plain", item.token);
                            if (event.dataTransfer) event.dataTransfer.effectAllowed = "move";
                            props.onDragStart?.(item);
                          }}
                          onDragEnd={() => props.onDragEnd?.()}
                          onDragOver={(event) => {
                            if (!props.editing) return;
                            event.preventDefault();
                            event.stopPropagation();
                            const rect = event.currentTarget.getBoundingClientRect();
                            props.onDragOverItem?.(
                              item,
                              event.clientY < rect.top + rect.height / 2 ? "before" : "after",
                            );
                          }}
                          onDrop={(event) => {
                            if (!props.editing) return;
                            event.preventDefault();
                            event.stopPropagation();
                            const rect = event.currentTarget.getBoundingClientRect();
                            props.onDropItem?.(
                              item,
                              event.clientY < rect.top + rect.height / 2 ? "before" : "after",
                            );
                          }}
                        >
                          <Show when={props.editing && !props.collapsed}>
                            <span
                              class="flex size-4 shrink-0 cursor-grab items-center justify-center text-subtle-foreground active:cursor-grabbing"
                              aria-hidden="true"
                            >
                              <GripVertical class="size-3" />
                            </span>
                          </Show>
                          <div class="min-w-0 flex-1">
                            <SidebarLink
                              item={item}
                              active={active()}
                              collapsed={props.collapsed}
                              editing={props.editing}
                              onNavigate={props.onNavigate}
                            />
                          </div>
                          <Show when={props.editing && !props.collapsed}>
                            <div class="absolute right-1 top-1/2 flex -translate-y-1/2 items-center gap-0.5">
                              <Button
                                type="button"
                                variant="ghost"
                                size="icon-sm"
                                class="text-subtle-foreground"
                                aria-label={`Move ${item.label} up`}
                                title="Move up"
                                disabled={position() <= 0}
                                onClick={(event: MouseEvent) => {
                                  event.preventDefault();
                                  event.stopPropagation();
                                  props.onMoveItem?.(item, -1);
                                }}
                              >
                                <ChevronUp class="size-3" />
                              </Button>
                              <Button
                                type="button"
                                variant="ghost"
                                size="icon-sm"
                                class="text-subtle-foreground"
                                aria-label={`Move ${item.label} down`}
                                title="Move down"
                                disabled={position() < 0 || position() >= siblings().length - 1}
                                onClick={(event: MouseEvent) => {
                                  event.preventDefault();
                                  event.stopPropagation();
                                  props.onMoveItem?.(item, 1);
                                }}
                              >
                                <ChevronDown class="size-3" />
                              </Button>
                              <Button
                                type="button"
                                variant="ghost"
                                size="icon-sm"
                                class={cn("text-subtle-foreground", pinned() && "text-foreground")}
                                aria-label={
                                  pinned()
                                    ? `Unpin ${item.label} from the sidebar`
                                    : `Pin ${item.label} to the sidebar`
                                }
                                aria-pressed={pinned() ? "true" : "false"}
                                title={pinned() ? "Unpin" : "Pin"}
                                onClick={(event: MouseEvent) => {
                                  event.preventDefault();
                                  event.stopPropagation();
                                  props.onTogglePin?.(item);
                                }}
                              >
                                <Pin class="size-3" />
                              </Button>
                            </div>
                          </Show>
                        </li>
                      );
                    }}
                  </For>
                </ul>
                <Show when={props.editing && items().length === 0 && !props.collapsed}>
                  <p class="rounded-md border border-dashed border-border/70 px-2 py-2 text-xs text-subtle-foreground">
                    Drop a page here to pin it.
                  </p>
                </Show>
              </div>
            </Show>
          );
        }}
      </For>
    </nav>
  );
}

function SidebarUpdate(props: { collapsed?: boolean }) {
  return (
    <Show when={pendingDeployment()}>
      <Tooltip>
        <TooltipTrigger as="span" class={props.collapsed ? "block" : "block w-full"}>
          <Button
            type="button"
            onClick={reloadForDeployment}
            aria-label="A new version is available. Reload to update."
            class={cn(
              "group mb-1 flex items-center rounded-md px-2 text-left",
              props.collapsed ? "mx-auto size-9 justify-center px-0" : "h-10 w-full",
            )}
          >
            <span class="relative flex size-6 shrink-0 items-center justify-center rounded-full border border-border bg-card text-muted-foreground transition-colors duration-150 ease-swift group-hover:text-foreground">
              <RefreshCw class="size-3.5" aria-hidden="true" />
              <span
                aria-hidden="true"
                class="absolute -right-0.5 -top-0.5 size-1.5 rounded-full bg-brand ring-2 ring-shell"
              />
            </span>
            <Show when={!props.collapsed}>
              <span class="min-w-0 flex-1" aria-hidden="true">
                <span class="block truncate text-xs font-medium leading-4 text-foreground">
                  Update available
                </span>
                <span class="block truncate text-xs text-muted-foreground">Reload to apply</span>
              </span>
            </Show>
          </Button>
        </TooltipTrigger>
        <TooltipContent side={props.collapsed ? "right" : "top"}>
          <p class="text-xs font-medium">A new version is available</p>
          <p class="mt-0.5 text-xs">
            Reload to get the latest changes. This page keeps working until you do.
          </p>
        </TooltipContent>
      </Tooltip>
    </Show>
  );
}

type SidebarResource = {
  readonly label: string;
  readonly href: string;
  readonly icon: (props: { class?: string }) => JSX.Element;
  readonly target?: "_self" | "_blank";
};

/**
 * The reference destinations that sit below the navigation: documentation,
 * feedback, the public repository and deployment support. They are fixed
 * chrome, so they never take part in sidebar editing or a saved layout.
 */
function SidebarResources(props: { collapsed?: boolean; onNavigate?: () => void }) {
  const support = () => supportUrl();

  const resources = (): SidebarResource[] => [
    { label: "Docs", href: "/docs/", icon: BookOpen, target: "_self" },
    {
      label: "Feedback",
      href: "mailto:hello@mattrax.app?subject=Mattrax%20feedback",
      icon: MessageSquare,
    },
    {
      label: "Star on GitHub",
      href: "https://github.com/mattrax/Mattrax",
      icon: Star,
      target: "_blank",
    },
    {
      label: "Get support",
      href: support(),
      icon: HelpCircle,
      target: support().startsWith("http") ? "_blank" : undefined,
    },
  ];

  return (
    <nav aria-label="Resources" class="flex flex-col">
      <For each={resources()}>
        {(resource) => (
          <a
            href={resource.href}
            target={resource.target}
            rel={resource.target === "_blank" ? "noopener" : undefined}
            onClick={() => props.onNavigate?.()}
            title={props.collapsed ? resource.label : undefined}
            class={cn(
              "group flex items-center rounded-md text-xs leading-none text-muted-foreground outline-none transition-colors duration-150 ease-swift hover:bg-hover hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/40",
              props.collapsed ? "mx-auto h-8 w-10 justify-center" : "h-7 gap-2 px-2",
            )}
          >
            <resource.icon class="size-3.5 shrink-0" />
            <Show when={!props.collapsed}>
              <span>{resource.label}</span>
            </Show>
          </a>
        )}
      </For>
    </nav>
  );
}

function SidebarPanel(props: {
  user: ShellUser | undefined;
  onSignOut: () => void | Promise<void>;
  activeId: string | undefined;
  items: NavItem[];
  settings?: NavItem;
  settingsActive?: boolean;
  path: string;
  label: string;
  collapsed?: boolean;
  editing?: boolean;
  draggingToken?: string;
  dropTarget?: { group: NavGroup; token?: string; position: "before" | "after" };
  onNavigate?: () => void;
  onSwitchTenant: (id: string, slug: string | undefined) => void;
  onToggleEditing: () => void;
  onReset: () => void;
  onDragStart: (item: NavItem) => void;
  onDragEnd: () => void;
  onDragOverItem: (item: NavItem, position: "before" | "after") => void;
  onDragOverGroup: (group: NavGroup) => void;
  onDropItem: (item: NavItem, position: "before" | "after") => void;
  onDropGroup: (group: NavGroup) => void;
  onTogglePin: (item: NavItem) => void;
  onMoveItem: (item: NavItem, direction: -1 | 1) => void;
  error?: string | null;
}) {
  return (
    <div class="flex h-full min-h-0 flex-col bg-shell">
      <div class="flex h-14 shrink-0 items-center justify-center px-4">
        <a
          href="/dashboard"
          class="flex items-center rounded-md outline-none transition-opacity duration-150 ease-swift hover:opacity-80 focus-visible:ring-2 focus-visible:ring-ring/60"
          aria-label="Mattrax home"
          onClick={() => props.onNavigate?.()}
        >
          <Show when={!props.collapsed} fallback={<BrandLogo mark class="text-lg" />}>
            <BrandLogo class="h-3" />
          </Show>
        </a>
      </div>

      <div class="px-2.5 pb-2">
        <TenantSwitcher
          activeId={props.activeId}
          userId={props.user?.id}
          collapsed={props.collapsed}
          onSwitchTenant={props.onSwitchTenant}
        />
      </div>

      <div class="no-scrollbar min-h-0 flex-1 overflow-y-auto px-2.5 pb-4">
        <NavGroups
          items={props.items}
          path={props.path}
          label={props.label}
          collapsed={props.collapsed}
          editing={props.editing}
          draggingToken={props.draggingToken}
          dropTarget={props.dropTarget}
          onNavigate={props.onNavigate}
          onDragStart={props.onDragStart}
          onDragEnd={props.onDragEnd}
          onDragOverItem={props.onDragOverItem}
          onDragOverGroup={props.onDragOverGroup}
          onDropItem={props.onDropItem}
          onDropGroup={props.onDropGroup}
          onTogglePin={props.onTogglePin}
          onMoveItem={props.onMoveItem}
        />
        <div class="mt-2 flex flex-col gap-1 border-t border-border/60 pt-2">
          <Show when={props.error}>
            <p role="alert" class="px-2 py-1 text-xs leading-relaxed text-destructive">
              {props.error}
            </p>
          </Show>
          <Button
            type="button"
            variant="ghost"
            size="xs"
            class={cn(
              "justify-start text-muted-foreground",
              props.collapsed && "mx-auto size-8 justify-center px-0",
            )}
            aria-pressed={props.editing ? "true" : "false"}
            aria-label={props.editing ? "Done editing the sidebar" : "Edit sidebar"}
            title={props.editing ? "Finish editing" : "Edit sidebar"}
            onClick={props.onToggleEditing}
          >
            <SlidersHorizontal class="size-3.5" />
            <Show when={!props.collapsed}>
              <span>{props.editing ? "Done" : "Edit sidebar"}</span>
            </Show>
          </Button>
          <Show when={props.editing}>
            <Button
              type="button"
              variant="ghost"
              size="xs"
              class={cn(
                "justify-start text-muted-foreground",
                props.collapsed && "mx-auto size-8 justify-center px-0",
              )}
              aria-label="Reset the sidebar to its default order"
              title="Reset sidebar"
              onClick={props.onReset}
            >
              <RotateCcw class="size-3.5" />
              <Show when={!props.collapsed}>
                <span>Reset</span>
              </Show>
            </Button>
          </Show>
        </div>
      </div>

      <Separator />
      <div class="shrink-0 px-2.5 py-2">
        <SidebarResources collapsed={props.collapsed} onNavigate={props.onNavigate} />
        <div class="mt-2 border-t border-border/60 pt-2">
          <SidebarUpdate collapsed={props.collapsed} />
          <Show when={props.settings}>
            {(item) => (
              <nav aria-label="Tenant settings" class="mb-1">
                <SidebarLink
                  item={item()}
                  active={props.settingsActive === true}
                  collapsed={props.collapsed}
                  onNavigate={props.onNavigate}
                />
              </nav>
            )}
          </Show>
        </div>
        <UserMenu user={props.user} onSignOut={props.onSignOut} collapsed={props.collapsed} />
      </div>
    </div>
  );
}

/**
 * The fallback for a route chunk that is still loading. It lives inside the
 * shell's main region, so a nested-route change keeps the sidebar, header and
 * this page's own layout mounted instead of replacing the whole dashboard with
 * the boot splash.
 */
function PageContentLoading() {
  return (
    <div class="flex flex-1 items-center justify-center py-24">
      <LoadingState label="Loading page…" size={18} />
    </div>
  );
}

/**
 * The hydration gate for dashboard page content.
 *
 * Page markup is data-independent, but the client resolves queries before
 * claiming it, so hydration would silently detach controls (column pickers,
 * filters, sort buttons). Rendering the page once hydration finishes keeps
 * every control live on cold loads. The loading frame itself is server-rendered
 * so a cold visit shows content-shaped chrome before the bundle and hydration
 * finish, instead of an empty main region.
 */
export function DashboardContentGate(props: {
  readonly server: boolean;
  readonly hydrated: boolean;
  readonly children: JSX.Element;
}) {
  return (
    <Show when={!props.server && props.hydrated} fallback={<PageContentLoading />}>
      <Loading fallback={<PageContentLoading />}>{props.children}</Loading>
    </Show>
  );
}

function ShellBreadcrumb(props: {
  tenantName: string | undefined;
  tenantHref: string | undefined;
  label: string;
}) {
  return (
    <nav aria-label="Breadcrumb" class="min-w-0">
      <ol class="flex min-w-0 items-center gap-1.5 text-xs">
        {/* Client-only: the server's account snapshot can name a tenant the
            client has not loaded yet, and a cold deep link must not show a
            tenant crumb it cannot confirm. */}
        <Show when={!isServer && Boolean(props.tenantName && props.tenantHref)}>
          <li class="hidden min-w-0 sm:block">
            <a
              href={props.tenantHref}
              class="block max-w-32 truncate text-muted-foreground outline-none transition-colors duration-150 ease-swift hover:text-foreground focus-visible:text-foreground"
            >
              {props.tenantName}
            </a>
          </li>
          <li aria-hidden="true" class="hidden text-subtle-foreground/70 sm:block">
            /
          </li>
        </Show>
        <li class="min-w-0">
          <span aria-current="page" class="block truncate font-medium text-foreground">
            {props.label}
          </span>
        </li>
      </ol>
    </nav>
  );
}

export function AppShell(props: {
  children: JSX.Element;
  user: ShellUser | undefined;
  onSignOut: () => void | Promise<void>;
}) {
  const location = useLocation();
  const isRouting = useIsRouting();
  const routeTenantId = createMemo(() => location.pathname.match(/^\/t\/([^/]+)/)?.[1]);
  const me = useQuery(() => meQueryOptions(props.user?.id));
  const [lastTenant, setLastTenant] = createSignal<string | undefined>();
  const [mobileNavOpen, setMobileNavOpen] = createSignal(false);

  /**
   * Swiping right from the left edge opens the navigation sheet on touch
   * layouts. It starts only in a narrow edge strip and commits only once the
   * movement is clearly horizontal, so vertical scrolling and horizontal
   * scrollers keep their own gestures.
   */
  let shell: HTMLDivElement | undefined;

  onSettled(() => {
    let start: { x: number; y: number } | undefined;
    const desktop = () => window.matchMedia?.("(min-width: 1024px)").matches === true;
    const anotherDialogOpen = () => document.querySelector('[data-slot="dialog-content"]') !== null;

    const begin = (event: TouchEvent) => {
      start = undefined;

      if (mobileNavOpen() || desktop() || anotherDialogOpen()) return;
      if (event.touches.length !== 1) return;

      const target = event.target instanceof Element ? event.target : null;

      if (isEdgeSwipeBlockedTarget(target)) return;

      const touch = event.touches[0];

      if (!touch || !isEdgeSwipeStart(touch.clientX)) return;

      start = { x: touch.clientX, y: touch.clientY };
    };

    const move = (event: TouchEvent) => {
      if (!start) return;

      const touch = event.touches[0];

      if (!touch) return;

      const deltaX = touch.clientX - start.x;
      const deltaY = touch.clientY - start.y;

      const axis = edgeSwipeAxis(deltaX, deltaY);

      if (axis === "vertical" || axis === "cancelled") {
        start = undefined;

        return;
      }

      if (edgeSwipeOpensSidebar(deltaX, deltaY)) {
        start = undefined;
        setMobileNavOpen(true);
      }
    };

    const end = () => {
      start = undefined;
    };

    shell?.addEventListener("touchstart", begin, { passive: true });
    shell?.addEventListener("touchmove", move, { passive: true });
    shell?.addEventListener("touchend", end, { passive: true });
    shell?.addEventListener("touchcancel", end, { passive: true });

    return () => {
      shell?.removeEventListener("touchstart", begin);
      shell?.removeEventListener("touchmove", move);
      shell?.removeEventListener("touchend", end);
      shell?.removeEventListener("touchcancel", end);
    };
  });

  // A tenant switch is a document navigation; the destination shell takes
  // focus from this one-shot flag, matching the SPA focus behaviour.
  onSettled(() => {
    if (window.sessionStorage.getItem("mattrax:focus-main-on-load") !== "1") return;

    window.sessionStorage.removeItem("mattrax:focus-main-on-load");
    requestAnimationFrame(() => document.getElementById("main")?.focus({ preventScroll: true }));
  });

  /**
   * Switch tenants with a document navigation.
   *
   * This is a full account context change, and the SPA transition is discarded
   * whenever the switcher is used from the mobile sheet's modal. A hard
   * navigation is the honest interaction; the destination shell moves focus to
   * main from the one-shot flag so keyboard users still land on the page.
   */
  const switchTenant = (id: string, slug: string | undefined) => {
    window.sessionStorage.setItem("mattrax:focus-main-on-load", "1");
    window.location.assign(routes.tenant(slug || id).overview());
  };
  const [sidebarCollapsed, setSidebarCollapsed] = createSignal(false);

  onSettled(() => {
    setLastTenant(readLastTenant());

    if (typeof localStorage !== "undefined") {
      setSidebarCollapsed(localStorage.getItem(SIDEBAR_COLLAPSED_KEY) === "1");
    }
  });

  const toggleSidebar = () => {
    const next = !sidebarCollapsed();

    setSidebarCollapsed(next);

    if (typeof localStorage !== "undefined") {
      localStorage.setItem(SIDEBAR_COLLAPSED_KEY, next ? "1" : "0");
    }
  };

  // Swap the device-wide preference for this account's own choice. The effect
  // re-runs if the session user changes (sign-in as someone else in this tab).
  createEffect(
    () => props.user?.id,
    (userId) => installTheme(userId),
  );

  createEffect(
    () => routeTenantId(),
    (id) => {
      if (!id) return;
      rememberTenant(id);
      setLastTenant(id);
    },
  );

  // A sheet left open while the route changes would cover the page it opened.
  createEffect(
    () => location.pathname,
    () => {
      setMobileNavOpen(false);
    },
  );

  const activeId = createMemo(() => {
    const routeKey = routeTenantId();

    if (routeKey) {
      const tenant = (settledQueryData(me)?.tenants ?? []).find(
        (entry) => entry.id === routeKey || entry.slug === routeKey,
      );

      return tenant?.id ?? routeKey;
    }

    const known = settledQueryData(me)?.tenants ?? [];

    return resolveLandingTenant(known, {
      defaultTenantId: settledQueryData(me)?.account.defaultTenantId,
      lastTenantId: lastTenant(),
    })?.id;
  });

  createEffect(
    () => activeId(),
    (id) => {
      if (!id) return;
      rememberTenant(id);
      setLastTenant(id);
    },
  );

  /** Link segment: the slug when the membership is known, so clicks never start on an id URL. */
  const tenantSegment = createMemo(() => {
    const key = routeTenantId();

    if (!key) return undefined;
    const tenant = (settledQueryData(me)?.tenants ?? []).find(
      (entry) => entry.id === key || entry.slug === key,
    );

    return tenant?.slug ?? key;
  });

  const scopedTenant = createMemo(() => (routeTenantId() ? activeId() : undefined));

  /** Non-tenant pages still carry the console chrome, built from the tenant
   * the switcher is showing rather than from the URL. */
  const navTenant = createMemo(() => {
    const segment = tenantSegment();

    if (segment) return segment;
    const id = activeId();

    if (!id) return undefined;

    return settledQueryData(me)?.tenants.find((tenant) => tenant.id === id)?.slug ?? id;
  });

  const { can } = useCan();

  // Mutations broadcast to other tabs under the tenant currently on screen.
  createEffect(
    () => scopedTenant() ?? null,
    (tenantId) => setCrossTabTenant(tenantId),
  );

  const [sidebarEditing, setSidebarEditing] = createSignal(false);
  const [sidebarError, setSidebarError] = createSignal<string | null>(null);
  const [draggingToken, setDraggingToken] = createSignal<string | undefined>();
  const [dropTarget, setDropTarget] = createSignal<
    { group: NavGroup; token?: string; position: "before" | "after" } | undefined
  >();

  // The preference is account-scoped. The cache paints the last known order
  // first; the query replaces it when the server answers.
  const sidebarPreferenceQuery = useQuery(() =>
    enterpriseQueries.sidebarPreference(activeId() ?? ""),
  );

  createEffect(
    () => props.user?.id,
    (userId) => configureSidebarPreference(userId),
  );

  createEffect(
    () => activeId(),
    (tenantId) => {
      setSidebarError(null);
      if (tenantId) hydrateSidebarPreference(tenantId);
    },
  );

  createEffect(
    () => ({ tenantId: activeId(), data: settledQueryData(sidebarPreferenceQuery) }),
    ({ tenantId, data }) => {
      if (!tenantId || !data) return;

      const migrated = migrateLegacyPinnedDashboards(tenantId, data.preference);

      if (!migrated) {
        rememberSidebarPreference(tenantId, data);

        return;
      }

      rememberSidebarPreference(tenantId, { ...data, preference: migrated.preference });

      if (!migrated.changed) {
        migrated.finish();

        return;
      }

      void saveSidebarPreference(tenantId, migrated.preference).then((saved) => {
        if (saved) migrated.finish();
        else
          setSidebarError(
            "Could not move your existing dashboard pins to this account. Try again.",
          );
      });
    },
  );

  const persistSidebar = async (
    tenantId: string,
    preference: Parameters<typeof saveSidebarPreference>[1],
  ) => {
    setSidebarError(null);
    const saved = await saveSidebarPreference(tenantId, preference);

    if (!saved)
      setSidebarError("Could not save your sidebar layout. Your previous order was kept.");

    return saved;
  };

  const visibleSections = createMemo(() =>
    navFor(navTenant()).filter((item) => !item.permission || can(item.permission)),
  );

  const sectionsById = createMemo(
    () => new Map(visibleSections().map((item) => [item.id, item] as const)),
  );

  const layout = createMemo(() =>
    resolveSidebarLayout(
      visibleSections().map((item) => item.id),
      sidebarPreferenceFor(activeId()),
    ),
  );

  const mainItems = createMemo<NavItem[]>(() =>
    layout().main.flatMap((id) => sectionsById().get(id) ?? []),
  );

  const pinnedItems = createMemo<NavItem[]>(() => {
    const tenant = navTenant();

    if (!tenant) return [];
    const canReadDashboards = can("dashboards.read");
    const dashboards = new Map(
      pinnedDashboardMetaFor(activeId()).map((dashboard) => [dashboard.id, dashboard] as const),
    );

    return layout().pinned.flatMap((token): NavItem[] => {
      if (isSidebarSectionToken(token)) {
        const section = sectionsById().get(sectionIdFromToken(token));

        if (!section) return [];

        return [
          {
            ...section,
            id: `pinned-section:${section.id}`,
            group: "pinned" as const,
          },
        ];
      }

      if (!isSidebarDashboardToken(token) || !canReadDashboards) return [];
      const dashboardId = dashboardIdFromToken(token);
      const known = dashboards.get(dashboardId);
      const href = routes.tenant(tenant).dashboard(dashboardId);

      return [
        {
          id: `pinned:${dashboardId}`,
          token,
          label: known?.name ?? "Dashboard",
          href,
          group: "pinned" as const,
          icon: (iconProps) => (
            <DashboardIcon icon={known?.icon} iconUrl={known?.iconUrl} class={iconProps.class} />
          ),
          match: (value: string) => value === href,
        },
      ];
    });
  });

  const navItems = createMemo<NavItem[]>(() => [...mainItems(), ...pinnedItems()]);

  const sidebarTokens = () => ({ main: layout().main, pinned: layout().pinned });

  const finishDrag = () => {
    setDraggingToken(undefined);
    setDropTarget(undefined);
  };

  const moveSidebarItem = (
    token: string | undefined,
    targetGroup: "main" | "pinned",
    targetToken?: string,
    position?: "before" | "after",
  ) => {
    const tenantId = activeId();

    if (!token || !tenantId) return;

    const next = applySidebarDrag({
      ...sidebarTokens(),
      token,
      targetGroup,
      targetToken,
      position,
    });

    void persistSidebar(tenantId, { order: next.main, pinned: next.pinned });
    finishDrag();
  };

  const toggleEditing = () => {
    const next = !sidebarEditing();

    // The pin and move controls only exist in the expanded rail, so entering
    // edit mode always reveals them instead of leaving a dead icon column.
    if (next && sidebarCollapsed()) toggleSidebar();
    if (!next) setSidebarError(null);
    setSidebarEditing(next);
    finishDrag();
  };

  const resetSidebar = () => {
    const tenantId = activeId();

    if (tenantId) void persistSidebar(tenantId, EMPTY_SIDEBAR_PREFERENCE);
    finishDrag();
  };

  const togglePin = (item: NavItem) => {
    moveSidebarItem(item.token, item.group === "pinned" ? "main" : "pinned");
  };

  const moveSidebarItemByStep = (item: NavItem, direction: -1 | 1) => {
    const tenantId = activeId();

    if (!tenantId) return;

    const group = item.group === "pinned" ? "pinned" : "main";
    const next = moveSidebarTokenByStep({
      ...sidebarTokens(),
      token: item.token,
      group,
      direction,
    });

    void persistSidebar(tenantId, { order: next.main, pinned: next.pinned });
  };

  /**
   * Settings is pinned to the sidebar footer, above the account row. Visibility
   * and the destination both come from the readable tab list, so a role whose
   * only settings access is `devices.read` (OS updates and Migration) sees the
   * entry and lands on that tab instead of General's denial.
   */
  const settings = createMemo<NavItem | undefined>(() => {
    const tenant = navTenant();

    if (!tenant) return undefined;
    const href = firstReadableSettingsTab(can, tenant);

    return href ? settingsNavItem(tenant, href) : undefined;
  });

  const settingsActive = createMemo(() => settings()?.match(location.pathname) ?? false);

  // A plain function, not a memo: during hydration a memo can keep the
  // server's value, and on a cold deep link that value can name the wrong
  // settings section until the route changes again.
  const pageLabel = () => {
    // Track the router so client navigations recompute, but prefer the address
    // bar: while an async route guard settles the router can still report the
    // parent path, and a cold deep link would name the wrong settings section.
    const routed = location.pathname;
    // On the server the router location can still be the parent layout while
    // the deep-link route resolves, so name the section from the actual
    // request URL. On the client prefer the address bar once hydrated.
    const requestUrl = isServer ? getRequestEvent()?.request.url : undefined;
    const path = requestUrl
      ? new URL(requestUrl).pathname
      : !isServer && isHydrated() && window.location.pathname
        ? window.location.pathname
        : routed;

    if (path === "/account") return "Account";

    if (path === "/tenants/new") return "Create tenant";

    if (path === "/dashboard") return "Tenant";

    if (path.startsWith("/docs")) return "Documentation";

    // Settings sections share one navigation entry; naming the section keeps
    // tabs, history and screen-reader announcements distinguishable. Anchor the
    // match to the route after the tenant: an unanchored `/settings` also
    // matches a tenant slug such as `settings-breadcrumb-tenant`.
    const settingsMatch = /^\/t\/[^/]+\/settings(?:\/([^/]+))?/.exec(path);

    if (settingsMatch) {
      const section = settingsTabById(settingsMatch[1] ?? "");

      if (section) return `Settings · ${section.label}`;
    }

    return navItems().find((item) => item.match(path))?.label ?? "Tenant";
  };

  const tenantName = createMemo(() => {
    const id = scopedTenant();

    if (!id) return undefined;

    return settledQueryData(me)?.tenants.find((tenant) => tenant.id === id)?.name;
  });

  /** Section plus tenant, so tabs and bookmarks distinguish their origin. */
  const pageTitle = () => {
    const label = pageLabel();
    const tenant = tenantName();

    return tenant ? `${label} · ${tenant}` : label;
  };

  createEffect(
    () => pageTitle(),
    (title) => {
      if (typeof document === "undefined") return;
      document.title = `${title} · Mattrax`;
    },
  );

  /**
   * After a completed pathname change, move focus to the main landmark so
   * keyboard and screen-reader users land on the new page instead of the link
   * they followed. Closing sheets and menus keep their content mounted for an
   * exit transition, so wait until those overlays and the route transition have
   * settled before moving focus. Query-string-only navigations (filters,
   * pagination) never trigger this because only the pathname is tracked.
   */
  let initialRoute = true;
  let pendingFocusPath: string | undefined;
  let focusFrame: number | undefined;
  let focusDeadline = 0;

  const cancelPendingFocus = () => {
    if (focusFrame !== undefined) cancelAnimationFrame(focusFrame);
    focusFrame = undefined;
    pendingFocusPath = undefined;
  };

  const focusMainWhenReady = () => {
    focusFrame = undefined;

    if (!pendingFocusPath || pendingFocusPath !== location.pathname) return;
    if (typeof document === "undefined") return;

    // Menus are non-modal and their exit transition must not hold focus on the
    // page the operator just left. Only modals and the palette own focus.
    const overlayOpen = document.querySelector(
      '[data-slot="dialog-content"], [data-slot="command-palette"]',
    );

    if (isRouting() || mobileNavOpen() || overlayOpen) {
      // A dialog that intentionally stays open must not cause a stale focus
      // jump when it is dismissed much later.
      if (performance.now() >= focusDeadline) {
        pendingFocusPath = undefined;

        return;
      }

      focusFrame = requestAnimationFrame(focusMainWhenReady);

      return;
    }

    pendingFocusPath = undefined;
    document.getElementById("main")?.focus({ preventScroll: true });
    announce(untrack(pageTitle));
  };

  onCleanup(cancelPendingFocus);

  createEffect(
    () => location.pathname,
    () => {
      if (initialRoute) {
        initialRoute = false;

        return;
      }

      if (typeof document === "undefined") return;

      cancelPendingFocus();

      // The shell scrolls inside `main`, not the document, so the router's
      // pathname change has to reset that scrollport explicitly.
      document.getElementById("main")?.scrollTo({ top: 0 });

      pendingFocusPath = location.pathname;
      focusDeadline = performance.now() + 2_000;
      focusFrame = requestAnimationFrame(focusMainWhenReady);
    },
  );

  return (
    <div
      ref={shell}
      data-slot="app-shell"
      class="flex h-dvh overflow-hidden bg-background text-foreground selection:bg-brand/30 selection:text-foreground"
    >
      <a
        href="#main"
        onClick={() => document.getElementById("main")?.focus({ preventScroll: true })}
        class="sr-only z-50 rounded-lg bg-primary px-3 py-2 text-xs font-medium text-primary-foreground focus:not-sr-only focus:fixed focus:left-3 focus:top-3"
      >
        Skip to content
      </a>

      <div
        data-slot="app-frame"
        class="flex h-full min-h-0 w-full min-w-0 overflow-hidden bg-shell"
      >
        <aside
          class={cn(
            "hidden h-full shrink-0 overflow-hidden border-r border-border transition-all duration-200 ease-swift lg:block",
            sidebarCollapsed() ? "w-16" : "w-61",
          )}
        >
          <SidebarPanel
            user={props.user}
            onSignOut={props.onSignOut}
            activeId={activeId()}
            items={navItems()}
            settings={settings()}
            settingsActive={settingsActive()}
            path={location.pathname}
            label="Primary"
            collapsed={sidebarCollapsed()}
            onSwitchTenant={switchTenant}
            editing={sidebarEditing()}
            draggingToken={draggingToken()}
            dropTarget={dropTarget()}
            onToggleEditing={toggleEditing}
            onReset={resetSidebar}
            onDragStart={(item) => setDraggingToken(item.token)}
            onDragEnd={finishDrag}
            onDragOverItem={(item, position) =>
              setDropTarget({ group: item.group, token: item.token, position })
            }
            onDragOverGroup={(group) => setDropTarget({ group, position: "after" })}
            onDropItem={(item, position) =>
              moveSidebarItem(
                draggingToken(),
                item.group === "pinned" ? "pinned" : "main",
                item.token,
                position,
              )
            }
            onDropGroup={(group) =>
              moveSidebarItem(draggingToken(), group === "pinned" ? "pinned" : "main")
            }
            onTogglePin={togglePin}
            onMoveItem={moveSidebarItemByStep}
            error={sidebarError()}
          />
        </aside>

        <div class="flex min-h-0 min-w-0 flex-1 flex-col">
          <header
            data-slot="app-header"
            class="relative z-40 shrink-0 border-b border-border bg-shell/95 backdrop-blur supports-[backdrop-filter]:bg-shell/85"
          >
            <div class="flex h-12 items-center gap-2 px-3 sm:px-5">
              <Button
                variant="ghost"
                size="icon-sm"
                class="lg:hidden"
                aria-label="Open navigation"
                onClick={() => setMobileNavOpen(true)}
              >
                <Menu class="size-4" />
              </Button>
              <a
                href="/dashboard"
                class="flex shrink-0 items-center rounded-md outline-none transition-opacity duration-150 ease-swift hover:opacity-80 focus-visible:ring-2 focus-visible:ring-ring/60 lg:hidden"
                aria-label="Mattrax home"
              >
                <BrandLogo class="h-3" />
              </a>
              <Button
                variant="ghost"
                size="icon-sm"
                class="hidden lg:inline-flex"
                aria-label={sidebarCollapsed() ? "Expand sidebar" : "Collapse sidebar"}
                aria-pressed={sidebarCollapsed() ? "true" : "false"}
                title={sidebarCollapsed() ? "Expand sidebar" : "Collapse sidebar"}
                onClick={toggleSidebar}
              >
                <Show when={sidebarCollapsed()} fallback={<PanelLeftClose class="size-4" />}>
                  <PanelLeftOpen class="size-4" />
                </Show>
              </Button>
              <span class="mx-1 hidden h-3.5 w-px bg-border lg:block" aria-hidden="true" />
              <div class="hidden min-w-0 flex-1 sm:block">
                <ShellBreadcrumb
                  tenantName={tenantName()}
                  tenantHref={
                    tenantSegment() ? routes.tenant(tenantSegment()).overview() : undefined
                  }
                  label={pageLabel()}
                />
              </div>
              <div class="ml-auto flex shrink-0 items-center gap-1 sm:ml-0">
                <SearchButton compact />
                <HelpMenu />
                <span
                  class="mx-0.5 hidden h-4 w-px bg-border sm:block lg:hidden"
                  aria-hidden="true"
                />
                <span class="lg:hidden">
                  <UserMenu user={props.user} onSignOut={props.onSignOut} variant="bar" />
                </span>
              </div>
            </div>

            {/* Route progress: a slim indeterminate segment pinned to the header
              edge. It disappears the moment the router settles, so it never
              competes with the page's own entrance. */}
            <Show when={isRouting()}>
              <div class="pointer-events-none absolute inset-x-0 bottom-0">
                <IndeterminateBar class="h-0.5" />
              </div>
            </Show>
          </header>

          <main
            id="main"
            tabindex="-1"
            aria-busy={isRouting() ? "true" : undefined}
            class={cn(
              "relative z-10 flex min-h-0 w-full flex-1 flex-col overflow-y-auto bg-page transition-opacity duration-150 ease-swift focus:outline-none",
              isRouting() && "opacity-70",
            )}
          >
            <Errored
              fallback={(error, reset) => (
                <ErrorPanel boundary="dashboard" error={error()} reset={reset} label="Dashboard" />
              )}
            >
              <DashboardContentGate server={isServer} hydrated={isHydrated()}>
                {props.children}
              </DashboardContentGate>
            </Errored>
          </main>
        </div>
      </div>

      <Sheet open={mobileNavOpen()} onOpenChange={setMobileNavOpen}>
        <SheetContent
          side="left"
          class="left-0 right-auto w-66 max-w-66 data-[starting-style]:-translate-x-full data-[ending-style]:-translate-x-full"
        >
          <SheetHeader class="sr-only">
            <SheetTitle>Navigation</SheetTitle>
            <SheetDescription>Dashboard sections and account menu</SheetDescription>
          </SheetHeader>
          <SidebarPanel
            user={props.user}
            onSignOut={props.onSignOut}
            activeId={activeId()}
            items={navItems()}
            settings={settings()}
            settingsActive={settingsActive()}
            path={location.pathname}
            label="Primary"
            onNavigate={() => setMobileNavOpen(false)}
            onSwitchTenant={switchTenant}
            editing={sidebarEditing()}
            draggingToken={draggingToken()}
            dropTarget={dropTarget()}
            onToggleEditing={toggleEditing}
            onReset={resetSidebar}
            onDragStart={(item) => setDraggingToken(item.token)}
            onDragEnd={finishDrag}
            onDragOverItem={(item, position) =>
              setDropTarget({ group: item.group, token: item.token, position })
            }
            onDragOverGroup={(group) => setDropTarget({ group, position: "after" })}
            onDropItem={(item, position) =>
              moveSidebarItem(
                draggingToken(),
                item.group === "pinned" ? "pinned" : "main",
                item.token,
                position,
              )
            }
            onDropGroup={(group) =>
              moveSidebarItem(draggingToken(), group === "pinned" ? "pinned" : "main")
            }
            onTogglePin={togglePin}
            onMoveItem={moveSidebarItemByStep}
            error={sidebarError()}
          />
        </SheetContent>
      </Sheet>

      <div role="status" aria-live="polite" aria-atomic="true" class="sr-only">
        {announcementText()}
      </div>
      <Toaster />
    </div>
  );
}
