import type { DeviceSearchQuery } from "@mattrax/enterprise-domain/client";
import type { FilterCondition } from "@mattrax/ui";
import {
  DEVICE_SEARCH_MAX_OFFSET,
  formatDeviceQueryText,
  parseDeviceQueryText,
} from "@mattrax/enterprise-domain/client";
import type { DeviceSearchParams } from "~/lib/routes";

/** The device table's default page size, shared with its preload key. */
export const DEVICE_LIST_DEFAULT_PAGE_SIZE = 50;

/**
 * The fleet table keeps the historical substring search by default.
 *
 * Prefix mode is index-backed and available from the "Starts with" control,
 * but it materialises every match before ordering. A broad prefix therefore
 * costs more than substring mode, which can stop as soon as the ordered name
 * index has produced a page. Making it the default would trade a slower broad
 * search for a faster selective one on every keystroke, so it stays opt-in.
 */
export const DEVICE_SEARCH_DEFAULT_MATCH = "substring" as const;

/** Free-text match modes the fleet table can request. */
export type DeviceSearchMatch = "substring" | "prefix";

export const DEVICE_LIST_MAX_PAGE_SIZE = 200;

export type DeviceFilterState = {
  status: string;
  proto: string;
  kind: string;
  groupId: string;
  health: string;
  push: string;
  lostMode: string;
  localAccount: string;
  setup: string;
  notSeenSince: string;
  activation: string;
  staleDays: string;
  attributeKey: string;
  attributeValue: string;
};

/**
 * Build the chips shown by the device table's FilterBar.
 *
 * Every filter the page applies must appear here. Otherwise a filter can be
 * active without a visible chip, and the next FilterBar edit resets it as if
 * it had never existed.
 */
export const deviceFilterConditions = (state: DeviceFilterState): FilterCondition[] => {
  const conditions: FilterCondition[] = [];

  if (state.status) conditions.push({ field: "status", operator: "is", values: [state.status] });

  if (state.proto) conditions.push({ field: "proto", operator: "is", values: [state.proto] });

  if (state.kind) conditions.push({ field: "kind", operator: "is", values: [state.kind] });

  if (state.groupId) conditions.push({ field: "groupId", operator: "is", values: [state.groupId] });

  if (state.health) conditions.push({ field: "health", operator: "is", values: [state.health] });

  if (state.push) conditions.push({ field: "push", operator: "is", values: [state.push] });

  if (state.lostMode)
    conditions.push({ field: "lostMode", operator: "is", values: [state.lostMode] });

  if (state.localAccount)
    conditions.push({ field: "localAccount", operator: "is", values: [state.localAccount] });

  if (state.setup) conditions.push({ field: "setup", operator: "is", values: [state.setup] });

  if (state.notSeenSince)
    conditions.push({
      field: "notSeenSince",
      operator: "is",
      values: [state.notSeenSince],
    });

  if (state.activation)
    conditions.push({ field: "activation", operator: "is", values: [state.activation] });

  if (state.staleDays)
    conditions.push({ field: "staleDays", operator: "is", values: [state.staleDays] });

  if (state.attributeKey)
    conditions.push({
      field: "attr:" + state.attributeKey,
      operator: "is",
      values: state.attributeValue ? [state.attributeValue] : [],
    });

  return conditions;
};

/**
 * The first-page query key for a device-list URL.
 *
 * The table derives its state from these parameters, so the preload builds the
 * same object the page will read. Presentation-only parameters (view, columns,
 * import) are ignored because they do not change the query.
 */
export const deviceSearchQueryFromParams = (params: DeviceSearchParams): DeviceSearchQuery => {
  const pageSizeValue = Number(params.pageSize ?? DEVICE_LIST_DEFAULT_PAGE_SIZE);
  const pageSize =
    Number.isInteger(pageSizeValue) &&
    pageSizeValue >= 1 &&
    pageSizeValue <= DEVICE_LIST_MAX_PAGE_SIZE
      ? pageSizeValue
      : DEVICE_LIST_DEFAULT_PAGE_SIZE;
  const pageValue = Number(params.page ?? "1");
  const page = Number.isInteger(pageValue) && pageValue >= 1 ? pageValue - 1 : 0;
  const attributeKey = params.attributeKey;
  const attributeValue = params.attributeValue;

  return {
    q: params.q || undefined,
    match: params.match ?? DEVICE_SEARCH_DEFAULT_MATCH,
    query: formatDeviceQueryText(parseDeviceQueryText(params.query)) || undefined,
    status: params.status,
    proto: params.proto,
    kind: params.kind,
    groupId: params.groupId || undefined,
    staleDays: params.staleDays ? Number(params.staleDays) : undefined,
    health: params.health,
    push: params.push,
    lostMode: params.lostMode,
    localAccount: params.localAccount,
    setup: params.setup,
    notSeenSince: params.notSeenSince || undefined,
    activation: params.activation,
    attributes:
      attributeKey && attributeValue
        ? JSON.stringify({ [attributeKey]: attributeValue })
        : undefined,
    sort: params.sort ?? "name",
    direction: params.direction ?? "asc",
    limit: pageSize,
    // Preload the same clamped slice the table will read; the API rejects
    // offsets beyond its ceiling, so a deep link cannot warm a rejected key.
    offset: Math.min(page * pageSize, DEVICE_SEARCH_MAX_OFFSET),
  };
};

/** A positive stale-day value the URL can carry, or `undefined`. */
export const staleDaysValue = (value: string | undefined): string | undefined => {
  if (!value) return undefined;

  const days = Number(value);

  return Number.isInteger(days) && days >= 1 && days <= 3650 ? String(days) : undefined;
};
