import * as DialogPrimitive from "@kobalte/core/dialog";
import { useLocation } from "@solidjs/router";
import { useNavigate } from "~/lib/navigation";
import { Option, Schema } from "effect";
import { useQuery } from "@tanstack/solid-query";
import { createEffect, createMemo, createSignal, For, onCleanup, onSettled, Show } from "solid-js";
import { debounce } from "@solid-primitives/scheduled";
import { Button } from "@mattrax/ui";
import { useTenantRouteParams } from "~/lib/route-params";
import { routes } from "~/lib/routes";
import {
  Activity,
  BookOpen,
  Boxes,
  KeyRound,
  Laptop,
  LayoutDashboard,
  LogOut,
  Package,
  Plus,
  Search,
  Settings,
  ShieldCheck,
  User,
  UsersRound,
} from "~/components/ui/app-icons";
import { authClient } from "~/lib/auth";
import {
  chord,
  isEditableTarget,
  matchesChord,
  registeredCommands,
  sequence,
  shortcutLabel,
} from "~/lib/commands";
import type { Command, CommandShortcut } from "~/lib/commands";
import {
  groupRank,
  indexCommands,
  matchesSearchTerm,
  searchRowCommand,
} from "~/lib/command-palette-search";
import { enterprise } from "~/lib/enterprise/clients";
import { enterpriseKeys } from "~/lib/enterprise/keys";
import { errorMessage, raisedFailure } from "~/lib/errors";
import { reportGlobalError } from "~/lib/global-errors";
import {
  firstReadableSettingsTab,
  MIGRATION_MOVE_PERMISSIONS,
  settingsTabPermissions,
  tenantSectionPermission,
} from "~/lib/settings-permissions";
import { useCan } from "~/lib/permissions";
import {
  migrationLandingHref,
  SETTINGS_TABS,
  settingsTabHref,
} from "~/components/settings/settings-tabs";
import type { SettingsTabId } from "~/components/settings/settings-tabs";
import { createPersistedSignal } from "~/lib/persisted-signal";
import { cn } from "~/lib/utils";
import { Input } from "@mattrax/ui";

const RECENTS_KEY = "mattrax:recents";

const SEARCH_LIMIT = 30;

/** Query-language health words that differ from the URL parameter value. */
const HEALTH_TOKEN_ALIASES = new Map([
  ["warning", "attention"],
  ["mia", "missing"],
]);

type Recent = { id: string; title: string; hint?: string; group: string; href: string };

const StoredRecent = Schema.Struct({
  id: Schema.String,
  title: Schema.optional(Schema.String),
  label: Schema.optional(Schema.String),
  hint: Schema.optional(Schema.String),
  group: Schema.String,
  href: Schema.String,
});

const decodeRecents = Schema.decodeUnknownOption(Schema.Array(StoredRecent));

/** Decode stored recents, including the older `label` field. */
function decodeStoredRecents(raw: string | null): Recent[] | undefined {
  if (raw === null) return undefined;

  try {
    const parsed = Option.getOrUndefined(decodeRecents(JSON.parse(raw)));

    if (parsed === undefined) return undefined;

    return parsed.map((item) => ({
      id: item.id,
      title: item.title ?? item.label ?? "",
      hint: item.hint,
      group: item.group,
      href: item.href,
    }));
  } catch {
    return undefined;
  }
}

const iconForGroup = (group: string): Command["icon"] => {
  if (group === "Devices") return Laptop;

  if (group === "People") return User;

  if (group === "Administrators") return KeyRound;

  if (group === "Groups") return UsersRound;

  if (group === "Policies") return ShieldCheck;

  if (group === "Applications") return Package;

  if (group === "Software") return Boxes;

  if (group === "Settings") return Settings;

  if (group === "Queries") return Search;

  if (group === "Actions") return Activity;

  return LayoutDashboard;
};

export default function CommandPalette(props: { initialOpen?: boolean } = {}) {
  const navigate = useNavigate();
  const location = useLocation();
  const tenantParams = useTenantRouteParams();
  const [open, setOpen] = createSignal(props.initialOpen ?? false);
  const { can, canAny } = useCan();
  const [query, setQuery] = createSignal("");
  const [debouncedQuery, setDebouncedQuery] = createSignal("");
  const [active, setActive] = createSignal(0);
  let opener: HTMLElement | null = null;
  const [recents, setRecents] = createPersistedSignal<Recent[]>({
    key: RECENTS_KEY,
    initial: [],
    decode: decodeStoredRecents,
  });
  const tenantId = () => tenantParams.tenantId;

  const tenant = () => {
    const id = tenantId();

    return id ? routes.tenant(id) : undefined;
  };

  const base = () => tenant()?.overview() ?? "";

  // Debounce search in the input handler so shortcut registration is not
  // delayed by derived work. The primitive clears its timer on component
  // cleanup.
  const setDebouncedQuerySoon = debounce((value: string) => setDebouncedQuery(value.trim()), 180);

  const updateQuery = (value: string) => {
    setQuery(value);
    setActive(0);
    setDebouncedQuerySoon(value);
  };

  const results = useQuery(() => ({
    queryKey: enterpriseKeys.search(tenantId(), debouncedQuery(), SEARCH_LIMIT),
    queryFn: () =>
      enterprise.search(tenantId(), {
        q: debouncedQuery(),
        limit: SEARCH_LIMIT,
      }),
    enabled: open() && Boolean(tenantId()) && debouncedQuery().length > 0,
  }));

  const navigable = (id: string, title: string, href: string, run: () => void): Command => ({
    id,
    title,
    href,
    group: "Navigation",
    icon: iconForGroup("Navigation"),
    run,
  });

  const builtIn = createMemo<Command[]>(() => {
    const id = tenantId();
    const go = (href: string) => () => navigate(href);

    const actions: Command[] = [
      {
        id: "account-settings",
        title: "Account settings",
        subtitle: "Profile, security, API tokens and sessions",
        group: "Actions",
        icon: User,
        href: "/account",
        keywords: ["profile", "security", "passkey", "mfa", "tokens", "sessions"],
        shortcut: chord(",", { mod: true }),
        run: go("/account"),
      },
      {
        id: "documentation",
        title: "Documentation",
        subtitle: "Open the Mattrax docs",
        group: "Actions",
        icon: BookOpen,
        keywords: ["docs", "help", "guide"],
        shortcut: sequence("g", "h"),
        run: () => window.location.assign("/docs/"),
      },
      {
        id: "system-status",
        title: "System status",
        group: "Actions",
        icon: Activity,
        keywords: ["status", "uptime", "incident"],
        run: () => window.open("https://status.otbeaumont.me", "_blank", "noopener"),
      },
      {
        id: "send-feedback",
        title: "Send feedback",
        group: "Actions",
        icon: BookOpen,
        keywords: ["support", "email", "contact"],
        run: () => window.location.assign("mailto:hello@mattrax.app?subject=Mattrax%20feedback"),
      },
      {
        id: "sign-out",
        title: "Sign out",
        group: "Actions",
        icon: LogOut,
        keywords: ["logout", "signout"],
        shortcut: chord("l", { mod: true, shift: true }),
        run: async () => {
          try {
            const result = await authClient.signOut();

            if (result.error) {
              reportGlobalError(result.error);

              return;
            }
          } catch (error) {
            reportGlobalError(raisedFailure(error));

            return;
          }

          window.location.assign("/login");
        },
      },
    ];

    if (!id) return actions;

    const nav = (command: Command) => ({ ...command, href: command.href ?? undefined });

    const tenantRoutes = routes.tenant(id);
    const settingsHref = firstReadableSettingsTab(can, id);

    const navigation: Command[] = [
      nav(
        navigable("nav-overview", "Overview", tenantRoutes.overview(), go(tenantRoutes.overview())),
      ),
      nav(
        navigable(
          "nav-dashboards",
          "Dashboards",
          tenantRoutes.dashboards(),
          go(tenantRoutes.dashboards()),
        ),
      ),
      nav(navigable("nav-devices", "Devices", tenantRoutes.devices(), go(tenantRoutes.devices()))),
      nav(navigable("nav-users", "Users", tenantRoutes.users(), go(tenantRoutes.users()))),
      nav(navigable("nav-groups", "Groups", tenantRoutes.groups(), go(tenantRoutes.groups()))),
      nav(
        navigable("nav-policies", "Policies", tenantRoutes.policies(), go(tenantRoutes.policies())),
      ),
      nav(
        navigable(
          "nav-applications",
          "Applications",
          tenantRoutes.applications(),
          go(tenantRoutes.applications()),
        ),
      ),
      nav(navigable("nav-scripts", "Scripts", tenantRoutes.scripts(), go(tenantRoutes.scripts()))),
      ...(settingsHref
        ? [nav(navigable("nav-settings", "Settings", settingsHref, go(settingsHref)))]
        : []),
    ];

    const shortcuts = new Map<string, CommandShortcut>([
      ["nav-overview", sequence("g", "o")],
      ["nav-dashboards", sequence("g", "b")],
      ["nav-devices", sequence("g", "d")],
      ["nav-users", sequence("g", "u")],
      ["nav-groups", sequence("g", "g")],
      ["nav-policies", sequence("g", "p")],
      ["nav-applications", sequence("g", "a")],
      ["nav-scripts", sequence("g", "s")],
      ["nav-settings", sequence("g", "t")],
    ]);

    const withShortcuts = navigation.flatMap((command) => {
      if (command.id === "nav-settings") {
        // Added only when a readable settings tab exists; keep it regardless of
        // the section-level tenant.read permission.
      } else {
        const section = command.id.replace("nav-", "");
        const required = tenantSectionPermission(section);

        if (required && !can(required)) return [];
      }

      const shortcut = shortcuts.get(command.id);

      return [shortcut ? { ...command, shortcut } : command];
    });

    const create: Command[] = [
      {
        id: "new-policy",
        title: "Create policy",
        group: "Actions",
        icon: Plus,
        href: routes.tenant(id).newPolicy(),
        keywords: ["new", "add", "policy"],
        shortcut: sequence("n", "p"),
        run: go(routes.tenant(id).newPolicy()),
      },
      {
        id: "new-group",
        title: "Create group",
        group: "Actions",
        icon: Plus,
        href: routes.tenant(id).newGroup(),
        keywords: ["new", "add", "group"],
        shortcut: sequence("n", "g"),
        run: go(routes.tenant(id).newGroup()),
      },
      {
        id: "new-dashboard",
        title: "Create dashboard",
        group: "Actions",
        icon: Plus,
        href: routes.tenant(id).dashboards(),
        keywords: ["new", "add", "dashboard", "overview", "widget"],
        shortcut: sequence("n", "d"),
        run: go(routes.tenant(id).dashboards()),
      },
      {
        id: "new-script",
        title: "Create script",
        group: "Actions",
        icon: Plus,
        href: `/t/${id}/scripts/new`,
        keywords: ["new", "add", "script", "automation", "shell"],
        shortcut: sequence("n", "s"),
        run: go(`/t/${id}/scripts/new`),
      },
      {
        id: "new-tenant",
        title: "Create tenant",
        group: "Actions",
        icon: Plus,
        href: "/tenants/new",
        keywords: ["new", "add", "tenant", "workspace"],
        shortcut: sequence("n", "t"),
        run: go("/tenants/new"),
      },
    ];

    const settingsKeywords: Record<SettingsTabId, ReadonlyArray<string>> = {
      "": ["profile", "branding", "name", "slug", "tenant id", "delete"],
      administrators: ["people", "users", "invite", "roles", "members", "accounts"],
      backups: ["backup", "restore", "snapshot", "retention", "pin"],
      approvals: ["four-eyes", "approve", "queue", "destructive", "policies"],
      identity: ["sso", "scim", "entra", "directory", "single sign-on"],
      enrollment: ["enroll", "onboarding", "link"],
      attributes: ["custom fields", "registry", "device attributes"],
      management: [
        "apns",
        "apple push",
        "scep",
        "android",
        "certificate",
        "abm",
        "autopilot",
        "graph",
        "delivery",
        "failures",
      ],
      migration: ["migrate", "jamf", "intune", "kandji", "cutover", "export", "import"],
      "os-updates": ["minimum version", "enforcement", "deferral", "software updates"],
      "self-service": ["portal", "self service", "catalogue", "apps", "member", "publish"],
      integrations: ["webhooks", "events", "api"],
      audit: ["events", "history", "export"],
      billing: ["plan", "invoice", "stripe", "usage"],
      storage: ["r2", "bucket", "files", "usage", "space", "cleanup"],
      about: ["version", "build", "github", "source", "licences", "licenses", "open source"],
    };

    const settings: Command[] = SETTINGS_TABS.map((tab) => {
      const settingsBase = `${base()}/settings`;
      const href =
        tab.id === "migration"
          ? migrationLandingHref(settingsBase, {
              cohorts: can("devices.read"),
              move: MIGRATION_MOVE_PERMISSIONS.some((permission) => can(permission)),
            })
          : settingsTabHref(settingsBase, tab.id);

      return {
        id: `settings-${tab.id || "general"}`,
        title: tab.id === "" ? "General settings" : tab.label,
        group: "Settings",
        icon: Settings,
        href,
        keywords: settingsKeywords[tab.id],
        run: go(href),
      };
    });

    const queries: Command[] = [
      {
        id: "query-attention",
        title: "Devices needing attention",
        group: "Queries",
        icon: Laptop,
        href: routes.tenant(id).devices({ health: "attention" }),
        keywords: ["unhealthy", "warning", "attention", "table", "filter"],
        run: go(routes.tenant(id).devices({ health: "attention" })),
      },
      {
        id: "query-critical",
        title: "Critical devices",
        group: "Queries",
        icon: Laptop,
        href: routes.tenant(id).devices({ health: "critical" }),
        keywords: ["unhealthy", "critical", "table", "filter"],
        run: go(routes.tenant(id).devices({ health: "critical" })),
      },
      {
        id: "query-stale",
        title: "Devices not seen in 7 days",
        group: "Queries",
        icon: Laptop,
        href: routes.tenant(id).devices({ health: "stale" }),
        keywords: ["stale", "offline", "not checking in", "table", "filter"],
        run: go(routes.tenant(id).devices({ health: "stale" })),
      },
      {
        id: "query-missing",
        title: "MIA devices",
        group: "Queries",
        icon: Laptop,
        href: routes.tenant(id).devices({ health: "missing" }),
        keywords: ["mia", "missing", "still enrolled", "not checking in", "table", "filter"],
        run: go(routes.tenant(id).devices({ health: "missing" })),
      },
      {
        id: "query-push-failing",
        title: "Apple push failures",
        group: "Queries",
        icon: Laptop,
        href: routes.tenant(id).devices({ push: "failing" }),
        keywords: ["apns", "push", "failing", "invalid", "table", "filter"],
        run: go(routes.tenant(id).devices({ push: "failing" })),
      },
      {
        id: "query-apple",
        title: "Apple devices",
        group: "Queries",
        icon: Laptop,
        href: routes.tenant(id).devices({ proto: "apple" }),
        keywords: ["mac", "ios", "ipados", "apple", "table", "filter"],
        run: go(routes.tenant(id).devices({ proto: "apple" })),
      },
      {
        id: "query-windows",
        title: "Windows devices",
        group: "Queries",
        icon: Laptop,
        href: routes.tenant(id).devices({ proto: "win" }),
        keywords: ["win", "windows", "table", "filter"],
        run: go(routes.tenant(id).devices({ proto: "win" })),
      },
      {
        id: "query-android",
        title: "Android devices",
        group: "Queries",
        icon: Laptop,
        href: routes.tenant(id).devices({ proto: "android" }),
        keywords: ["android", "table", "filter"],
        run: go(routes.tenant(id).devices({ proto: "android" })),
      },
    ];

    return [
      ...actions,
      ...create.filter((command) => {
        if (command.id === "new-policy") return can("policies.write");

        if (command.id === "new-group") return can("groups.write");

        if (command.id === "new-dashboard") return can("dashboards.write");

        if (command.id === "new-script") return can("scripts.write");

        return true;
      }),
      ...withShortcuts,
      ...settings.filter((command) => {
        const key = command.id.replace("settings-", "");

        return canAny(settingsTabPermissions(key === "general" ? "" : key));
      }),
      ...(can("devices.read") ? queries : []),
    ];
  });

  /** Turn "devices critical apple" into a filtered device table command. */
  const deviceQuery = createMemo<Command | undefined>(() => {
    const id = tenantId();

    if (!id || !can("devices.read")) return undefined;
    const term = query().trim().toLowerCase();
    const match = /^devices?\b\s*(.*)$/.exec(term);

    if (!match) return undefined;
    const rest = match[1]?.trim() ?? "";

    if (!rest) return undefined;
    const params = new URLSearchParams();
    const words: string[] = [];

    for (const token of rest.split(/\s+/)) {
      if (
        [
          "critical",
          "attention",
          "warning",
          "healthy",
          "unknown",
          "stale",
          "mia",
          "missing",
        ].includes(token)
      ) {
        params.set("health", HEALTH_TOKEN_ALIASES.get(token) ?? token);
        continue;
      }

      if (["apple", "mac", "ios", "ipados"].includes(token)) {
        params.set("proto", "apple");
        continue;
      }

      if (["windows", "win"].includes(token)) {
        params.set("proto", "win");
        continue;
      }

      if (token === "android") {
        params.set("proto", "android");
        continue;
      }

      if (["enrolled", "enrolling", "unenrolling", "unenrolled"].includes(token)) {
        params.set("status", token);
        continue;
      }

      if (["failing", "invalid"].includes(token)) {
        params.set("push", token);
        continue;
      }

      const days = /^(\d+)d$/.exec(token);

      if (days) {
        params.set("staleDays", days[1]);
        continue;
      }

      words.push(token);
    }

    if (words.length > 0) {
      params.set("q", words.join(" "));
      // The palette's phrase is a deliberate text search, so keep the wide
      // coverage it was built against even if the table later changes defaults.
      params.set("match", "substring");
    }

    if ([...params.keys()].length === 0) return undefined;
    const href = `${base()}/devices?${params.toString()}`;

    return {
      id: "query-devices-dynamic",
      title: `Show devices: ${rest}`,
      subtitle: "Build a filtered device table",
      group: "Queries",
      icon: Laptop,
      href,
      run: () => navigate(href),
    };
  });

  const serverItems = createMemo<Command[]>(() => {
    const id = tenantId();

    if (!id || results.status !== "success") return [];

    return (results.data?.rows ?? []).flatMap((row): Command[] => {
      const command = searchRowCommand(row, id);

      if (!command || !can(command.permission)) return [];

      return [
        {
          id: command.id,
          title: command.title,
          subtitle: command.subtitle,
          group: command.group,
          icon: iconForGroup(command.group),
          href: command.href,
          keywords: command.keywords,
          run: () => navigate(command.href),
        },
      ];
    });
  });

  /**
   * The server caps each result group at `SEARCH_LIMIT`, not the merged list.
   * Truncation therefore means "this group may have more", and the palette
   * keeps every returned row so a broad term cannot silently drop later groups
   * such as Applications or Software.
   */
  const truncated = createMemo(() => {
    const counts = new Map<string, number>();

    for (const item of serverItems()) counts.set(item.group, (counts.get(item.group) ?? 0) + 1);

    return [...counts.values()].some((count) => count >= SEARCH_LIMIT);
  });

  const allCommands = createMemo<Command[]>(() => [
    // The device query mirrors the typed phrase exactly, so it leads: pressing
    // Enter runs what the operator asked for rather than the closest static
    // preset. Group ordering still files it under Queries when rendered.
    ...(deviceQuery() ? [deviceQuery()!] : []),
    ...registeredCommands(),
    ...builtIn(),
    ...serverItems(),
  ]);

  const items = createMemo<Command[]>(() => {
    const term = query().trim().toLowerCase();

    if (!term) {
      const recent: Command[] = recents().map((entry) => ({
        id: entry.id,
        title: entry.title,
        subtitle: entry.hint,
        group: "Recent",
        icon: iconForGroup(entry.group),
        href: entry.href,
        run: () => navigate(entry.href),
      }));

      const seen = new Set(recent.map((entry) => entry.id));
      const pageCommands = registeredCommands();
      const pageIds = new Set(pageCommands.map((command) => command.id));

      const actions = builtIn().filter(
        (command) =>
          (command.group === "Actions" || command.group === "Navigation") &&
          !seen.has(command.id) &&
          !pageIds.has(command.id),
      );

      return [...recent, ...pageCommands, ...actions];
    }

    return allCommands().filter((command) => matchesSearchTerm(command, term));
  });

  const grouped = createMemo(() => {
    const map = new Map<string, Command[]>();

    for (const item of items()) {
      const list = map.get(item.group) ?? [];
      list.push(item);
      map.set(item.group, list);
    }

    return [...map.entries()].sort(([left], [right]) => groupRank(left) - groupRank(right));
  });

  /**
   * The rows in the order they are rendered. Grouping reorders `items()`, so
   * selection, `aria-activedescendant` and Enter must all index this list
   * rather than the pre-group order, or the highlighted row and the announced
   * one disagree.
   */
  const visible = createMemo(() => grouped().flatMap(([, groupItems]) => groupItems));

  /** O(1) lookups for the three index reads every option row makes. */
  const visibleIndex = createMemo(() => indexCommands(visible()));

  const remember = (item: Command) => {
    if (!item.href || item.group === "Actions") return;

    const next: Recent[] = [
      {
        id: item.id,
        title: item.title,
        hint: item.subtitle,
        group: item.group,
        href: item.href,
      },
      ...recents().filter((entry) => entry.id !== item.id),
    ].slice(0, 8);

    setRecents(next);
  };

  const rememberOpener = () => {
    opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  };

  /**
   * Close and restore focus. The dialog is mounted only while open (see the
   * render), so the primitive's own close-auto-focus cannot run; we return to
   * the element that opened the palette, falling back to the main landmark
   * when that element has left the page (for example after a navigation).
   */
  let focusMainOnClose = false;

  const close = () => {
    setOpen(false);

    const target = focusMainOnClose ? undefined : opener;

    focusMainOnClose = false;
    requestAnimationFrame(() => {
      (target?.isConnected ? target : document.getElementById("main"))?.focus({
        preventScroll: true,
      });
    });
  };

  /**
   * Selection is remembered through this variable rather than a signal write:
   * writing palette state in the same tick as a navigation cancels Solid
   * Router's transition, so the route change would never commit. The close
   * effect records it after the navigation settles.
   */
  let pendingRecent: Command | undefined;

  const resetSearch = () => {
    setDebouncedQuerySoon.clear();
    setQuery("");
    setDebouncedQuery("");
  };

  /** Run a non-navigation command and close the palette. */
  const runAction = (item: Command) => {
    pendingRecent = item;

    // Let the command's own handler run before the dialog unmounts.
    void item.run();
    queueMicrotask(close);
  };

  const run = (item: Command | undefined) => {
    if (!item) return;

    if (item.href) {
      // Anchor clicks navigate through the router's document handler; this
      // branch serves the keyboard (Enter) and direct invocation.
      pendingRecent = item;
      navigate(item.href);

      return;
    }

    runAction(item);
  };

  /**
   * One polite announcement for the search lifecycle. It is derived from the
   * debounced term and the query state, so typing does not produce a message
   * per keystroke.
   */
  const statusText = createMemo(() => {
    if (!debouncedQuery()) return "";

    if (results.isFetching) return "Searching…";

    if (results.error) return "Search failed.";

    const count = items().length;

    if (count === 0) return "No results.";

    return `${count} result${count === 1 ? "" : "s"}${
      truncated() ? `, showing the first ${SEARCH_LIMIT} per type` : ""
    }.`;
  });

  createEffect(
    () => ({ path: location.pathname, open: open() }),
    ({ open }) => {
      if (open) return;

      const selected = pendingRecent;
      pendingRecent = undefined;

      setActive(0);
      resetSearch();

      if (!selected) return;

      try {
        remember(selected);
      } catch {
        // Recents are a convenience; storage may be unavailable or full.
      }
    },
  );

  createEffect(
    () => items().length,
    (length) => {
      if (length > 0 && active() >= length) setActive(length - 1);

      if (length === 0 && active() !== 0) setActive(0);
    },
  );

  // Close after the router commits a navigation. Closing in the command
  // handler's own tick cancels the transition in Solid Router 2.
  createEffect(
    () => ({ path: location.pathname, search: location.search }),
    (next, previous) => {
      if (!previous || !open()) return;

      if (next.path !== previous.path || next.search !== previous.search) {
        // A new page owns focus after navigation. A query-only change keeps the
        // user's place in the current view and restores the palette opener.
        focusMainOnClose = next.path !== previous.path;
        close();
      }
    },
  );

  // Kobalte's dismissable layer stops Escape in the capture phase before it
  // reaches the combobox in this RC. Close from the window capture handler.
  createEffect(
    () => open(),
    (isOpen) => {
      if (!isOpen || typeof window === "undefined") return;

      const onKeyDown = (event: KeyboardEvent) => {
        if (event.key !== "Escape" || !open()) return;

        event.preventDefault();
        event.stopPropagation();
        close();
      };

      window.addEventListener("keydown", onKeyDown, true);
      onCleanup(() => window.removeEventListener("keydown", onKeyDown, true));
    },
  );

  onSettled(() => {
    let pendingSequence = "";
    let sequenceTimer: ReturnType<typeof setTimeout> | undefined;

    const clearSequence = () => {
      pendingSequence = "";
      clearTimeout(sequenceTimer);
    };

    const sequenceCommands = () =>
      allCommands().filter(
        (command) =>
          command.shortcut?.kind === "sequence" && (!command.enabled || command.enabled()),
      );

    const chordCommands = () =>
      allCommands().filter(
        (command) => command.shortcut?.kind === "chord" && (!command.enabled || command.enabled()),
      );

    const runShortcut = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.repeat || event.isComposing) return false;
      const editable = isEditableTarget(event.target);
      const mod = event.metaKey || event.ctrlKey;

      for (const command of chordCommands()) {
        const shortcut = command.shortcut;

        if (shortcut?.kind !== "chord") continue;

        if (!matchesChord(shortcut, event)) continue;

        if (editable && !mod) continue;
        event.preventDefault();
        void command.run();
        clearSequence();

        return true;
      }

      if (mod || event.altKey || editable) {
        if (!pendingSequence) return false;
        clearSequence();

        return false;
      }

      const key = event.key.toLowerCase();
      const prefix = pendingSequence + key;
      const commands = sequenceCommands();

      const exact = commands.find(
        (command) =>
          command.shortcut?.kind === "sequence" &&
          command.shortcut.keys.join(" ").toLowerCase() === prefix,
      );

      if (exact) {
        event.preventDefault();
        clearSequence();
        void exact.run();

        return true;
      }

      const hasLonger = commands.some(
        (command) =>
          command.shortcut?.kind === "sequence" &&
          command.shortcut.keys.join(" ").toLowerCase().startsWith(`${prefix} `),
      );

      if (hasLonger) {
        event.preventDefault();
        pendingSequence = `${prefix} `;
        clearTimeout(sequenceTimer);
        sequenceTimer = setTimeout(clearSequence, 1200);

        return true;
      }

      if (pendingSequence) clearSequence();

      const startsSequence = commands.some(
        (command) => command.shortcut?.kind === "sequence" && command.shortcut.keys[0] === key,
      );

      if (startsSequence) {
        event.preventDefault();
        pendingSequence = `${key} `;
        clearTimeout(sequenceTimer);
        sequenceTimer = setTimeout(clearSequence, 1200);

        return true;
      }

      return false;
    };

    const handler = (event: KeyboardEvent) => {
      if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "k") {
        event.preventDefault();
        clearSequence();

        if (open()) {
          close();
        } else {
          rememberOpener();
          setOpen(true);
        }

        return;
      }

      if (!open() && runShortcut(event)) return;
    };

    const openEvent = () => {
      rememberOpener();
      setOpen(true);
    };

    window.addEventListener("keydown", handler);
    window.addEventListener("mattrax:open-command-palette", openEvent);

    return () => {
      clearTimeout(sequenceTimer);
      window.removeEventListener("keydown", handler);
      window.removeEventListener("mattrax:open-command-palette", openEvent);
    };
  });

  let input: HTMLInputElement | undefined;

  // Kobalte's focus scope mounts the portal before it can take focus, so the
  // input is focused on the next frame; the dialog remains the trap owner.
  createEffect(
    () => open(),
    (isOpen) => {
      if (!isOpen) return;

      requestAnimationFrame(() => input?.focus({ preventScroll: true }));
    },
  );

  /** Keys belong to the dialog while it is open, so they run in the event. */
  const onContentKeyDown = (event: KeyboardEvent) => {
    if (event.key === "Escape") {
      event.preventDefault();
      close();

      return;
    }

    if (event.key === "ArrowDown") {
      event.preventDefault();
      setActive((value) => Math.min(value + 1, Math.max(0, items().length - 1)));

      return;
    }

    if (event.key === "ArrowUp") {
      event.preventDefault();
      setActive((value) => Math.max(value - 1, 0));

      return;
    }

    if (event.key === "Enter") {
      event.preventDefault();
      run(visible()[active()]);
    }
  };

  const groupDomId = (group: string) =>
    `command-palette-group-${group.toLowerCase().replaceAll(/[^a-z0-9]+/g, "-")}`;

  return (
    <>
      <Show when={open()}>
        {/*
        A fresh uncontrolled dialog per open. The window shortcut and the header
        button both flip `open`, and mounting the primitive fresh keeps its own
        open state authoritative while it is on screen (Escape, light dismiss and
        command selection all unmount it).
      */}
        <DialogPrimitive.Root
          defaultOpen
          modal={false}
          onOpenChange={(next) => !next && setOpen(false)}
        >
          <DialogPrimitive.Portal>
            <DialogPrimitive.Overlay
              class="palette-overlay fixed inset-0 z-50 bg-scrim backdrop-blur-sm"
              onPointerDown={(event) => {
                if (event.target === event.currentTarget) close();
              }}
            />
            <DialogPrimitive.Content
              data-slot="command-palette"
              aria-modal="true"
              class="palette-card fixed inset-x-0 top-1/10 z-50 mx-auto w-full max-w-2xl overflow-hidden rounded-lg border border-border bg-popover text-foreground shadow-2xl outline-none"
              onKeyDown={onContentKeyDown}
            >
              <DialogPrimitive.Title class="sr-only">Search Mattrax</DialogPrimitive.Title>
              <DialogPrimitive.Description class="sr-only">
                Search settings, devices, applications, software, policies, people, and commands.
                Use the arrow keys to move through results and Enter to run the highlighted one.
              </DialogPrimitive.Description>

              <div class="flex items-center gap-2 border-b border-border px-4 py-3">
                <Search class="size-4" />
                <Input
                  ref={(element) => {
                    input = element;
                  }}
                  role="combobox"
                  aria-expanded={items().length > 0 ? "true" : "false"}
                  aria-controls="command-palette-list"
                  aria-autocomplete="list"
                  aria-label="Search settings, devices, applications, software, policies, people or commands"
                  aria-activedescendant={
                    visible()[active()] ? `command-palette-option-${active()}` : undefined
                  }
                  value={query()}
                  onInput={(event) => updateQuery(event.currentTarget.value)}
                  onKeyDown={(event) => {
                    if (event.key === "Tab") {
                      // Non-modal dialog: keep Tab in the field rather than
                      // letting it walk into the page behind the overlay.
                      event.preventDefault();

                      return;
                    }

                    if (event.key === "Escape") {
                      event.preventDefault();
                      close();

                      return;
                    }

                    if (event.key !== "Enter" || event.isComposing) return;

                    // Some primitives stop Enter before it bubbles to the dialog,
                    // so run the active item directly from the combobox.
                    event.preventDefault();
                    run(visible()[active()]);
                  }}
                  placeholder="Search or run a command…"
                  class="flex-1"
                />
                <kbd class="hidden rounded border border-border px-1.5 py-0.5 text-xs text-muted-foreground sm:inline">
                  esc
                </kbd>
              </div>

              <Show when={results.error}>
                {(error) => (
                  <div
                    role="alert"
                    class="mx-3 mt-2 rounded-md border border-destructive/25 bg-destructive/[0.07] px-3 py-2.5"
                  >
                    <div class="flex items-start justify-between gap-3">
                      <div class="min-w-0">
                        <p class="text-xs font-medium text-foreground">Search failed</p>
                        <p class="mt-0.5 text-xs leading-relaxed text-muted-foreground">
                          {errorMessage(error(), "Search is unavailable right now.")}
                        </p>
                      </div>
                      <Button
                        size="xs"
                        variant="outline"
                        disabled={results.isFetching}
                        onClick={() => void results.refetch()}
                      >
                        {results.isFetching ? "Retrying…" : "Try again"}
                      </Button>
                    </div>
                  </div>
                )}
              </Show>

              <div class="max-h-full overflow-auto overscroll-contain p-2">
                <div
                  id="command-palette-list"
                  role="listbox"
                  aria-label="Search results"
                  aria-busy={results.isFetching ? "true" : undefined}
                >
                  <For each={grouped()}>
                    {([group, groupItems]) => (
                      <div role="group" aria-labelledby={groupDomId(group)} class="mb-1">
                        <p
                          id={groupDomId(group)}
                          class="px-3 py-1.5 text-xs font-medium text-muted-foreground"
                        >
                          {group}
                        </p>
                        <For each={groupItems}>
                          {(item) => {
                            const index = () => visibleIndex().get(item) ?? -1;

                            return (
                              <a
                                href={item.href ?? "#"}
                                role="option"
                                tabindex="-1"
                                id={`command-palette-option-${index()}`}
                                aria-selected={active() === index() ? "true" : "false"}
                                onClick={(event) => {
                                  if (item.href) {
                                    // Remember after the route change commits;
                                    // writing palette state here would cancel the
                                    // router's transition.
                                    pendingRecent = item;

                                    // Selecting the page already on screen does
                                    // not change the location, so the close
                                    // effect never runs; close here instead.
                                    const target = new URL(item.href, window.location.href);

                                    if (
                                      target.pathname === location.pathname &&
                                      target.search === location.search
                                    ) {
                                      event.preventDefault();
                                      close();
                                    }

                                    return;
                                  }

                                  event.preventDefault();
                                  runAction(item);
                                }}
                                class={cn(
                                  "flex w-full items-center gap-2.5 rounded-md px-3 py-2 text-left text-xs",
                                  active() === index() ? "bg-hover" : "hover:bg-hover",
                                )}
                              >
                                <Show when={item.icon}>
                                  {(icon) => {
                                    const Icon = icon();

                                    return <Icon class="size-4 shrink-0 text-muted-foreground" />;
                                  }}
                                </Show>
                                <span class="min-w-0 flex-1">
                                  <span class="block truncate font-medium text-foreground">
                                    {item.title}
                                  </span>
                                  <Show when={item.subtitle}>
                                    <span class="mt-0.5 block truncate text-xs text-muted-foreground">
                                      {item.subtitle}
                                    </span>
                                  </Show>
                                </span>
                                <Show when={item.shortcut}>
                                  {(shortcut) => (
                                    <kbd class="hidden shrink-0 rounded border border-border bg-surface px-1.5 py-0.5 font-sans text-xs text-foreground/75 sm:inline">
                                      {shortcutLabel(shortcut())}
                                    </kbd>
                                  )}
                                </Show>
                              </a>
                            );
                          }}
                        </For>
                      </div>
                    )}
                  </For>
                </div>

                <Show when={items().length === 0 && !results.error}>
                  <div class="px-3 py-8 text-center">
                    <p class="text-xs text-muted-foreground">No results.</p>
                    <p class="mt-1 text-xs text-muted-foreground">
                      Try a device, application, software title, policy, person, setting or a query
                      like “devices critical”.
                    </p>
                  </div>
                </Show>
              </div>

              <div role="status" aria-live="polite" aria-atomic="true" class="sr-only">
                {statusText()}
              </div>

              <div class="hidden flex-wrap items-center justify-between gap-2 border-t border-border px-4 py-2 text-xs text-muted-foreground sm:flex">
                <span class="hidden sm:inline">↑↓ navigate · ↵ run · esc close</span>
                <Show
                  when={truncated()}
                  fallback={<span class="hidden sm:inline">Shortcuts work outside this menu</span>}
                >
                  <span>Showing first {SEARCH_LIMIT} per type</span>
                </Show>
              </div>
            </DialogPrimitive.Content>
          </DialogPrimitive.Portal>
        </DialogPrimitive.Root>
      </Show>
    </>
  );
}
