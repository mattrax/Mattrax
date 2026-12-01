import { createSignal } from "solid-js";
import { isServer } from "@solidjs/web";
import { Option, Schema } from "effect";
import {
  SidebarPreferenceResponse,
  SIDEBAR_DASHBOARD_PREFIX,
  SIDEBAR_SECTION_PREFIX,
} from "@mattrax/enterprise-domain/client";
import type { SidebarPinnedDashboard, SidebarPreference } from "@mattrax/enterprise-domain/client";
import { enterprise } from "~/lib/enterprise/clients";

/**
 * Personal sidebar layout: a local paint cache plus the account-scoped API.
 *
 * The browser stores the last server answer per tenant so the rail can paint
 * the member's order before the request completes. The server copy is still
 * authoritative; a successful fetch replaces the cache and animates any move.
 */
export type SidebarPreferenceState = {
  readonly preference: SidebarPreference;
  readonly dashboards: ReadonlyArray<SidebarPinnedDashboard>;
};

export const EMPTY_SIDEBAR_PREFERENCE: SidebarPreference = { order: [], pinned: [] };

export const sidebarSectionToken = (id: string) => `${SIDEBAR_SECTION_PREFIX}${id}`;

export const sidebarDashboardToken = (id: string) => `${SIDEBAR_DASHBOARD_PREFIX}${id}`;

export const isSidebarSectionToken = (token: string) => token.startsWith(SIDEBAR_SECTION_PREFIX);

export const isSidebarDashboardToken = (token: string) =>
  token.startsWith(SIDEBAR_DASHBOARD_PREFIX);

export const sectionIdFromToken = (token: string) => token.slice(SIDEBAR_SECTION_PREFIX.length);

export const dashboardIdFromToken = (token: string) => token.slice(SIDEBAR_DASHBOARD_PREFIX.length);

const CACHE_PREFIX = "mattrax:sidebar-preference";
const LEGACY_PINNED_KEY = "mattrax:pinned-dashboards";
const decodeCached = Schema.decodeUnknownOption(SidebarPreferenceResponse);

const LegacyPinnedDashboard = Schema.Struct({
  tenantId: Schema.String,
  dashboardId: Schema.String,
  name: Schema.String,
});

const decodeLegacyPins = Schema.decodeUnknownOption(Schema.Array(LegacyPinnedDashboard));

const [state, setState] = createSignal<Record<string, SidebarPreferenceState>>({});
let accountId: string | undefined;

/** Scope the browser cache to the signed-in account. */
export function configureSidebarPreference(accountIdValue: string | undefined) {
  if (accountId === accountIdValue) return;

  accountId = accountIdValue;
  // Cached rows are account-scoped, so another account must never inherit the
  // previous member's rail while the first request is in flight.
  setState({});
}

const cacheKey = (tenantId: string) => `${CACHE_PREFIX}:${accountId ?? "anonymous"}:${tenantId}`;

const readCached = (tenantId: string): SidebarPreferenceState | undefined => {
  if (isServer) return undefined;

  try {
    const raw = window.localStorage.getItem(cacheKey(tenantId));

    if (!raw) return undefined;

    return Option.getOrUndefined(decodeCached(JSON.parse(raw) as unknown));
  } catch {
    return undefined;
  }
};

const writeCached = (tenantId: string, value: SidebarPreferenceState) => {
  if (isServer) return;

  try {
    window.localStorage.setItem(cacheKey(tenantId), JSON.stringify(value));
  } catch {
    // Storage can be disabled or full; the in-memory copy still works.
  }
};

const publish = (tenantId: string, value: SidebarPreferenceState, cache = true) => {
  setState((current) => ({ ...current, [tenantId]: value }));
  if (cache) writeCached(tenantId, value);
};

type LegacyPinnedStorage = Pick<Storage, "getItem" | "setItem" | "removeItem">;

export type LegacyPinMigration = {
  readonly preference: SidebarPreference;
  /** False when every legacy pin was already on the account. */
  readonly changed: boolean;
  /** Consume this tenant's legacy entries after the server accepted the save. */
  readonly finish: () => void;
};

/**
 * Move dashboard pins written by the old browser-local picker onto the account.
 * The legacy key is not account-scoped, so consume it once for this tenant and
 * leave other tenants' entries for their own first visit. The caller only calls
 * `finish` after a successful server save, so a failed migration can retry.
 */
export function migrateLegacyPinnedDashboards(
  tenantId: string,
  current: SidebarPreference,
  storage?: LegacyPinnedStorage,
): LegacyPinMigration | undefined {
  const store = storage ?? (isServer ? undefined : window.localStorage);

  if (!store) return undefined;

  try {
    const raw = store.getItem(LEGACY_PINNED_KEY);

    if (!raw) return undefined;

    const decoded = Option.getOrUndefined(decodeLegacyPins(JSON.parse(raw) as unknown));

    if (!decoded) return undefined;

    const mine = decoded.filter((entry) => entry.tenantId === tenantId);

    if (mine.length === 0) return undefined;

    const pinned = [...current.pinned];

    for (const pin of mine) {
      const token = sidebarDashboardToken(pin.dashboardId);

      if (!pinned.includes(token)) pinned.push(token);
    }

    const finish = () => {
      try {
        const latest = Option.getOrUndefined(
          decodeLegacyPins(JSON.parse(store.getItem(LEGACY_PINNED_KEY) ?? "[]") as unknown),
        );
        const remaining = (latest ?? decoded).filter((entry) => entry.tenantId !== tenantId);

        if (remaining.length === 0) store.removeItem(LEGACY_PINNED_KEY);
        else store.setItem(LEGACY_PINNED_KEY, JSON.stringify(remaining));
      } catch {
        // The save succeeded; a storage failure only leaves the legacy key for
        // a later retry.
      }
    };

    return {
      preference: { ...current, pinned },
      changed: pinned.length !== current.pinned.length,
      finish,
    };
  } catch {
    return undefined;
  }
}

/** Paint the cached copy for this tenant if the API answer has not arrived. */
export function hydrateSidebarPreference(tenantId: string) {
  if (state()[tenantId]) return;
  const cached = readCached(tenantId);

  if (cached) publish(tenantId, cached, false);
}

/** Apply a server answer (or an optimistic edit) to the rail. */
export function rememberSidebarPreference(
  tenantId: string,
  value: SidebarPreferenceState,
  cache = true,
) {
  publish(tenantId, value, cache);
}

export const sidebarPreferenceState = (tenantId: string | undefined) =>
  tenantId ? state()[tenantId] : undefined;

export const sidebarPreferenceFor = (tenantId: string | undefined): SidebarPreference =>
  (tenantId ? state()[tenantId]?.preference : undefined) ?? EMPTY_SIDEBAR_PREFERENCE;

export const pinnedDashboardsFor = (
  tenantId: string | undefined,
): ReadonlyArray<SidebarPinnedDashboard> => (tenantId ? (state()[tenantId]?.dashboards ?? []) : []);

export const isDashboardPinned = (tenantId: string | undefined, dashboardId: string): boolean =>
  sidebarPreferenceFor(tenantId).pinned.includes(sidebarDashboardToken(dashboardId));

/** Save an optimistic layout and then persist it; a failure restores the last server copy. */
export async function saveSidebarPreference(
  tenantId: string,
  preference: SidebarPreference,
): Promise<boolean> {
  const previous = state()[tenantId];
  const optimistic: SidebarPreferenceState = {
    preference,
    dashboards: previous?.dashboards ?? [],
  };

  publish(tenantId, optimistic);

  try {
    const response = await enterprise.saveSidebarPreference(tenantId, preference);
    publish(tenantId, response);

    return true;
  } catch {
    if (previous) publish(tenantId, previous);
    else {
      setState((current) => {
        const next = { ...current };
        delete next[tenantId];

        return next;
      });

      if (!isServer) {
        try {
          window.localStorage.removeItem(cacheKey(tenantId));
        } catch {
          // Storage can be disabled; there is no cached copy to clear.
        }
      }
    }

    return false;
  }
}

/** Pin or unpin a dashboard; true when the account copy was saved. */
export async function togglePinnedDashboard(input: {
  readonly tenantId: string;
  readonly dashboardId: string;
  readonly name?: string;
  readonly icon?: string | null;
  readonly iconUrl?: string | null;
}): Promise<boolean> {
  const current = sidebarPreferenceFor(input.tenantId);
  const token = sidebarDashboardToken(input.dashboardId);
  const exists = current.pinned.includes(token);
  const pinned = exists
    ? current.pinned.filter((value) => value !== token)
    : [...current.pinned, token];
  const known = state()[input.tenantId]?.dashboards ?? [];
  const dashboards: ReadonlyArray<SidebarPinnedDashboard> = exists
    ? known.filter((dashboard) => dashboard.id !== input.dashboardId)
    : [
        ...known.filter((dashboard) => dashboard.id !== input.dashboardId),
        {
          id: input.dashboardId,
          name: input.name ?? "Dashboard",
          icon: (input.icon ?? null) as SidebarPinnedDashboard["icon"],
          iconUrl: input.iconUrl ?? null,
        },
      ];

  const previous = state()[input.tenantId];
  publish(input.tenantId, { preference: { ...current, pinned }, dashboards });

  try {
    const response = await enterprise.saveSidebarPreference(input.tenantId, {
      ...current,
      pinned,
    });
    publish(input.tenantId, response);

    return true;
  } catch {
    if (previous) publish(input.tenantId, previous);

    return false;
  }
}

/** Remove exactly one deleted dashboard from the rail. */
export async function removePinnedDashboard(
  tenantId: string,
  dashboardId: string,
): Promise<boolean> {
  const current = sidebarPreferenceFor(tenantId);
  const token = sidebarDashboardToken(dashboardId);

  if (!current.pinned.includes(token)) return true;

  return saveSidebarPreference(tenantId, {
    ...current,
    pinned: current.pinned.filter((value) => value !== token),
  });
}

/** Drop a deleted dashboard from the rail without waiting for a refetch. */
export function prunePinnedDashboards(tenantId: string, dashboardIds: ReadonlySet<string>): void {
  const current = sidebarPreferenceFor(tenantId);
  const pinned = current.pinned.filter(
    (token) => !isSidebarDashboardToken(token) || dashboardIds.has(dashboardIdFromToken(token)),
  );

  if (pinned.length === current.pinned.length) return;

  void saveSidebarPreference(tenantId, { ...current, pinned });
}

/**
 * Resolve the stored order against the sections this role can currently see.
 * New sections append, removed or forbidden sections disappear, and a section
 * cannot appear in both the main rail and the pinned area.
 */
export type SidebarLayout = {
  readonly main: ReadonlyArray<string>;
  readonly pinned: ReadonlyArray<string>;
  readonly pinnedSections: ReadonlyArray<string>;
  readonly pinnedDashboards: ReadonlyArray<string>;
};

export function resolveSidebarLayout(
  defaultSectionIds: ReadonlyArray<string>,
  preference: SidebarPreference | undefined,
): SidebarLayout {
  const known = new Set(defaultSectionIds);
  const seen = new Set<string>();
  const order: string[] = [];

  for (const id of preference?.order ?? []) {
    if (!known.has(id) || seen.has(id)) continue;
    seen.add(id);
    order.push(id);
  }

  for (const id of defaultSectionIds) {
    if (seen.has(id)) continue;
    seen.add(id);
    order.push(id);
  }

  const pinned = (preference?.pinned ?? []).filter((token) => {
    if (isSidebarDashboardToken(token)) return true;
    if (isSidebarSectionToken(token)) return known.has(sectionIdFromToken(token));

    return false;
  });
  const pinnedSections = pinned.flatMap((token) =>
    isSidebarSectionToken(token) ? [sectionIdFromToken(token)] : [],
  );
  const pinnedDashboardIds = pinned.flatMap((token) =>
    isSidebarDashboardToken(token) ? [dashboardIdFromToken(token)] : [],
  );
  const pinnedIds = new Set(pinnedSections);

  return {
    main: order.filter((id) => !pinnedIds.has(id)),
    pinned,
    pinnedSections,
    pinnedDashboards: pinnedDashboardIds,
  };
}

export type SidebarDropPosition = "before" | "after";

/**
 * Move one token between or within the main and pinned lists. Dropping a
 * built-in section on the main list unpins it; dropping a dashboard there
 * removes it from the rail because dashboards only live in the pinned area.
 */
export type SidebarMove = { readonly main: string[]; readonly pinned: string[] };

export function applySidebarDrag(input: {
  readonly main: ReadonlyArray<string>;
  readonly pinned: ReadonlyArray<string>;
  readonly token: string;
  readonly targetGroup: "main" | "pinned";
  readonly targetToken?: string;
  readonly position?: SidebarDropPosition;
}): SidebarMove {
  // Dropping a row on itself is a no-op, not an append to the end.
  if (input.targetToken === input.token)
    return { main: [...input.main], pinned: [...input.pinned] };

  const sectionId = isSidebarSectionToken(input.token)
    ? sectionIdFromToken(input.token)
    : undefined;
  const main = input.main.filter((id) => id !== sectionId);
  const pinned = input.pinned.filter((token) => token !== input.token);
  const insert = <T>(values: ReadonlyArray<T>, index: number, value: T): T[] => [
    ...values.slice(0, index),
    value,
    ...values.slice(index),
  ];

  if (input.targetGroup === "main") {
    if (!sectionId) return { main: input.main.filter((id) => id !== sectionId), pinned };

    if (!input.targetToken || !isSidebarSectionToken(input.targetToken))
      return { main: [...main, sectionId], pinned };

    const target = sectionIdFromToken(input.targetToken);
    const index = main.indexOf(target);
    const at = index < 0 ? main.length : input.position === "after" ? index + 1 : index;

    return { main: insert(main, at, sectionId), pinned };
  }

  const index = input.targetToken ? pinned.indexOf(input.targetToken) : -1;
  const at = index < 0 ? pinned.length : input.position === "after" ? index + 1 : index;

  return { main, pinned: insert(pinned, at, input.token) };
}

/** Move one row one place with the keyboard/touch controls. */
export function moveSidebarTokenByStep(input: {
  readonly main: ReadonlyArray<string>;
  readonly pinned: ReadonlyArray<string>;
  readonly token: string;
  readonly group: "main" | "pinned";
  readonly direction: -1 | 1;
}): SidebarMove {
  const list = input.group === "main" ? input.main : input.pinned;
  const key =
    input.group === "main" && isSidebarSectionToken(input.token)
      ? sectionIdFromToken(input.token)
      : input.token;
  const index = list.indexOf(key);
  const targetIndex = index + input.direction;

  if (index < 0 || targetIndex < 0 || targetIndex >= list.length)
    return { main: [...input.main], pinned: [...input.pinned] };

  const target = list[targetIndex]!;

  return applySidebarDrag({
    main: input.main,
    pinned: input.pinned,
    token: input.token,
    targetGroup: input.group,
    targetToken: input.group === "main" ? `${SIDEBAR_SECTION_PREFIX}${target}` : target,
    position: input.direction === 1 ? "after" : "before",
  });
}
