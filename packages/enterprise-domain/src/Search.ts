import { AccountId, DeviceId, GroupId, PreRegistrationId, ViewId } from "@mattrax/crypto";
import { Option, Schema } from "effect";
import { DeviceGroupRelation, DeviceHealth } from "./Device.js";
import { DeviceProtocol } from "./Device.js";
import { DeviceRow } from "./Device.js";
import { DeviceStatus } from "./Device.js";
import { GroupNode } from "./Group.js";
import { GroupMembershipKind } from "./Group.js";
import { GroupRelation } from "./Group.js";
import { GroupRow } from "./Group.js";
import { NullableString } from "./Errors.js";
import { PolicyRow } from "./Policy.js";
import { ApplicationRow } from "./Application.js";
import { WindowsActivationStatus } from "./deviceInventory.js";

/**
 * Page size the legacy complete-list endpoints return when a caller asks for
 * none. They used to return the whole tenant collection; a bounded default
 * keeps one tenant's fleet from deciding the response size.
 */
export const LEGACY_LIST_DEFAULT_LIMIT = 100;

/** Largest page a legacy complete-list endpoint will serve in one response. */
export const LEGACY_LIST_MAX_LIMIT = 500;

/**
 * Offset page for the legacy collection endpoints.
 *
 * These endpoints predate the server-paginated search endpoints and still back
 * tables, exports and pickers. They now serve a bounded, ordered page and
 * report the tenant total, so a caller that needs the complete set can page
 * through it explicitly instead of receiving it by accident.
 */
export const LegacyListQuery = Schema.Struct({
  limit: Schema.optional(Schema.Number),
  offset: Schema.optional(Schema.Number),
});

export type LegacyListQuery = typeof LegacyListQuery.Type;

/** Fields every legacy list response adds to describe its page. */
export const LegacyListPage = {
  /** Rows in the whole tenant collection, ignoring the page window. */
  total: Schema.Number,
};

export const DeviceListResponse = Schema.Struct({
  rows: Schema.Array(DeviceRow),
  ...LegacyListPage,
});

export const DevicePreRegistrationRow = Schema.Struct({
  id: PreRegistrationId.schema,
  serial: Schema.String,
  name: Schema.optional(NullableString),
  assetTag: Schema.optional(NullableString),
  notes: Schema.optional(NullableString),
  groupId: Schema.optional(Schema.NullOr(GroupId.schema)),
  groupName: Schema.optional(NullableString),
  consumedDeviceId: Schema.optional(Schema.NullOr(DeviceId.schema)),
  createdAt: Schema.String,
  updatedAt: Schema.String,
});

export type DevicePreRegistrationRow = typeof DevicePreRegistrationRow.Type;

export const DevicePreRegistrationListResponse = Schema.Struct({
  rows: Schema.Array(DevicePreRegistrationRow),
});

export type DevicePreRegistrationListResponse = typeof DevicePreRegistrationListResponse.Type;

export const DevicePreRegistrationImportRow = Schema.Struct({
  serial: Schema.String,
  name: Schema.optional(NullableString),
  assetTag: Schema.optional(NullableString),
  notes: Schema.optional(NullableString),
  /** Tenant-scoped group id. Mutually exclusive with `groupName` when both resolve. */
  groupId: Schema.optional(Schema.NullOr(GroupId.schema)),
  /** Tenant-scoped group name; resolved case-insensitively. */
  groupName: Schema.optional(NullableString),
});

export type DevicePreRegistrationImportRow = typeof DevicePreRegistrationImportRow.Type;

export const DevicePreRegistrationImportRequest = Schema.Struct({
  rows: Schema.Array(DevicePreRegistrationImportRow),
});

export type DevicePreRegistrationImportRequest = typeof DevicePreRegistrationImportRequest.Type;

export const DevicePreRegistrationImportResult = Schema.Struct({
  serial: Schema.String,
  status: Schema.Literals(["created", "updated", "error"]),
  id: Schema.optional(Schema.NullOr(PreRegistrationId.schema)),
  error: Schema.optional(NullableString),
});

export type DevicePreRegistrationImportResult = typeof DevicePreRegistrationImportResult.Type;

export const DevicePreRegistrationImportResponse = Schema.Struct({
  results: Schema.Array(DevicePreRegistrationImportResult),
  created: Schema.Number,
  updated: Schema.Number,
  failed: Schema.Number,
});

export type DevicePreRegistrationImportResponse = typeof DevicePreRegistrationImportResponse.Type;

export const GroupListResponse = Schema.Struct({
  rows: Schema.Array(GroupRow),
  ...LegacyListPage,
});

/**
 * A group named by another group's rules, with the membership the preview
 * resolved. `problem` explains a circular, missing or skipped reference.
 */
export const GroupPreviewReference = Schema.Struct({
  id: GroupId.schema,
  name: Schema.String,
  count: Schema.Number,
  problem: Schema.optional(NullableString),
});

export type GroupPreviewReference = typeof GroupPreviewReference.Type;

/**
 * Live membership preview. Dynamic groups evaluate their rules without
 * materialising anything, so the dashboard can show a count while the rule
 * builder is being edited.
 */
export const GroupPreviewResponse = Schema.Struct({
  groupId: GroupId.schema,
  kind: GroupMembershipKind,
  count: Schema.Number,
  devices: Schema.Array(GroupRelation),
  evaluatedAt: Schema.String,
  /** Why the group was skipped, for example a circular group reference. */
  problem: Schema.optional(NullableString),
  references: Schema.optional(Schema.Array(GroupPreviewReference)),
});

export type GroupPreviewResponse = typeof GroupPreviewResponse.Type;

export const SortDirection = Schema.Literals(["asc", "desc"]);

export type SortDirection = typeof SortDirection.Type;

export const PolicyListResponse = Schema.Struct({
  rows: Schema.Array(PolicyRow),
  ...LegacyListPage,
});

/**
 * Server-side entity list pagination.
 *
 * The catalogue and directory lists share one query shape: a bounded offset
 * page with a deterministic order, free-text search and the table's encoded
 * filter conditions. Each entity narrows `sort` to the columns it can order
 * in SQL.
 */
const EntityListQueryFields = {
  /** Free text, matched against the columns the table shows. */
  q: Schema.optional(Schema.String),
  /** Shareable conditions encoded by `formatEntityQuery`. */
  query: Schema.optional(Schema.String),
  limit: Schema.optional(Schema.Number),
  /**
   * Rows to skip. Values beyond {@link DEVICE_SEARCH_MAX_OFFSET} are rejected
   * rather than silently clamped, so a paged view cannot repeat a slice.
   */
  offset: Schema.optional(Schema.Number),
  direction: Schema.optional(SortDirection),
};

export const POLICY_LIST_SORTS = ["name", "priority", "updatedAt", "createdAt"] as const;

export const PolicyListSort = Schema.Literals(POLICY_LIST_SORTS);

export type PolicyListSort = typeof PolicyListSort.Type;

export const PolicySearchQuery = Schema.Struct({
  ...EntityListQueryFields,
  sort: Schema.optional(PolicyListSort),
});

export type PolicySearchQuery = typeof PolicySearchQuery.Type;

export const PolicySearchResponse = Schema.Struct({
  policies: Schema.Array(PolicyRow),
  total: Schema.Number,
});

export type PolicySearchResponse = typeof PolicySearchResponse.Type;

export const GROUP_LIST_SORTS = ["name", "kind", "updatedAt", "createdAt"] as const;

export const GroupListSort = Schema.Literals(GROUP_LIST_SORTS);

export type GroupListSort = typeof GroupListSort.Type;

export const GroupSearchQuery = Schema.Struct({
  ...EntityListQueryFields,
  sort: Schema.optional(GroupListSort),
});

export type GroupSearchQuery = typeof GroupSearchQuery.Type;

export const GroupSearchResponse = Schema.Struct({
  groups: Schema.Array(GroupRow),
  total: Schema.Number,
});

export type GroupSearchResponse = typeof GroupSearchResponse.Type;

export const APPLICATION_LIST_SORTS = [
  "name",
  "platform",
  "source",
  "updatedAt",
  "createdAt",
] as const;

export const ApplicationListSort = Schema.Literals(APPLICATION_LIST_SORTS);

export type ApplicationListSort = typeof ApplicationListSort.Type;

export const ApplicationSearchQuery = Schema.Struct({
  ...EntityListQueryFields,
  sort: Schema.optional(ApplicationListSort),
});

export type ApplicationSearchQuery = typeof ApplicationSearchQuery.Type;

export const ApplicationSearchResponse = Schema.Struct({
  applications: Schema.Array(ApplicationRow),
  total: Schema.Number,
});

export type ApplicationSearchResponse = typeof ApplicationSearchResponse.Type;

export const USER_LIST_SORTS = ["name", "email", "source", "updatedAt", "createdAt"] as const;

export const UserListSort = Schema.Literals(USER_LIST_SORTS);

export type UserListSort = typeof UserListSort.Type;

export const USER_SEARCH_STATUSES = ["active", "disabled", "all"] as const;

export const UserSearchStatus = Schema.Literals(USER_SEARCH_STATUSES);

export type UserSearchStatus = typeof UserSearchStatus.Type;

/** Paged, searchable directory people for assignment pickers. */
export const UserSearchQuery = Schema.Struct({
  ...EntityListQueryFields,
  sort: Schema.optional(UserListSort),
  /**
   * Defaults to active people. Pickers ignore leavers unless the caller asks
   * for them, so the page count and empty state describe the same rows.
   */
  status: Schema.optional(UserSearchStatus),
});

export type UserSearchQuery = typeof UserSearchQuery.Type;

export const DIRECTORY_GROUP_LIST_SORTS = ["name", "source", "updatedAt", "createdAt"] as const;

export const DirectoryGroupListSort = Schema.Literals(DIRECTORY_GROUP_LIST_SORTS);

export type DirectoryGroupListSort = typeof DirectoryGroupListSort.Type;

/** Paged, searchable directory (IdP) groups for user-assignment pickers. */
export const DirectoryGroupSearchQuery = Schema.Struct({
  ...EntityListQueryFields,
  sort: Schema.optional(DirectoryGroupListSort),
});

export type DirectoryGroupSearchQuery = typeof DirectoryGroupSearchQuery.Type;

export const DeviceSearchSort = Schema.Literals([
  "name",
  "lastSeenAt",
  "enrolledAt",
  "status",
  /** Worst health first when ascending (critical, missing, attention, unknown, healthy). */
  "health",
  /** Windows activation: unreported first, then activated, not-activated, unknown. */
  "activation",
]);

export type DeviceSearchSort = typeof DeviceSearchSort.Type;

export const DeviceHealthFilter = Schema.Literals([
  "healthy",
  "attention",
  "missing",
  "critical",
  "unknown",
  "stale",
]);

/**
 * Device family refinement on top of the existing protocol. An Apple Watch is
 * an Apple device (`proto` stays `apple`); this filter only narrows the fleet
 * to watches without inventing a second transport.
 */
export const DeviceKind = Schema.Literal("watch");

export type DeviceKind = typeof DeviceKind.Type;

export type DeviceHealthFilter = typeof DeviceHealthFilter.Type;

/**
 * Deepest offset the device search accepts.
 *
 * The window is bounded because an offset page makes the database walk and
 * discard every skipped row. It is shared with the web client so the infinite
 * table and deep links stop here instead of requesting a rejected page. Bulk
 * selection also walks the same endpoint, so its cap must not exceed this.
 */
export const DEVICE_SEARCH_MAX_OFFSET = 10_000;

/**
 * Server-side device list filters. Every field is optional; the backend applies
 * a bounded default page size and treats an empty query as "all devices".
 */
export const DeviceSearchQuery = Schema.Struct({
  /**
   * Free text, matched case-insensitively against the columns the device table
   * shows: name (management and device-reported), serial, model, model
   * identifier, platform label, status, OS version/edition/build, group names,
   * asset tag, notes, attribute values and `enrolledAt`/`lastSeenAt`.
   *
   * Timestamps are matched in UTC using `YYYY-MM-DD`, `HH:mm`, `DD/MM/YYYY`
   * (either order; slash dates are ambiguous) and month-name forms such as
   * `4 Mar 2026`. A bare number only counts as a date when it is a real
   * four-digit year.
   */
  q: Schema.optional(Schema.String),
  /**
   * How `q` is matched.
   *
   * `substring` (the API default) keeps the historical `LIKE '%text%'` coverage
   * across every searchable column. Selective terms use the ngram FULLTEXT
   * index with LIKE verification; broad or very short terms keep LIKE.
   * `prefix` matches `LIKE 'text%'` through per-column `UNION ALL` branches on
   * the tenant-leading indexes for name, serial and dmIdentifier. The device
   * table offers it as an opt-in "Starts with" mode. See
   * `docs/manage/devices.md`.
   */
  match: Schema.optional(Schema.Literals(["substring", "prefix"])),
  /** Shareable structured filter encoded by `formatDeviceQueryText`. */
  query: Schema.optional(Schema.String),
  status: Schema.optional(DeviceStatus),
  proto: Schema.optional(DeviceProtocol),
  /** Narrow Apple devices to Apple Watch (watchOS/model identifier). */
  kind: Schema.optional(Schema.Literal("watch")),
  /** Only devices that are members of this group. */
  groupId: Schema.optional(Schema.String),
  /** ISO timestamp; only devices last seen before it. */
  notSeenSince: Schema.optional(Schema.String),
  /** Shorthand for `notSeenSince = now - staleDays`; 0 or omitted disables it. */
  staleDays: Schema.optional(Schema.Number),
  /** Only devices whose derived health rollup matches this level. */
  health: Schema.optional(DeviceHealthFilter),
  /** Only Apple devices whose APNs delivery is failing or has an invalid token. */
  push: Schema.optional(Schema.Literals(["failing", "invalid"])),
  /** Only Apple devices currently in Lost Mode (or explicitly not in it). */
  lostMode: Schema.optional(Schema.String),
  /**
   * macOS local-account risk filters. `multiple-admins` and
   * `unmanaged-admin` only match accounts whose administrator status is
   * known: Apple's `UserList` normally does not report it.
   */
  localAccount: Schema.optional(Schema.String),
  /**
   * ADE setup state. `awaiting` matches devices held in Setup Assistant;
   * `complete` matches devices that were released (or never awaited).
   */
  setup: Schema.optional(Schema.Literals(["awaiting", "complete"])),
  /**
   * Windows activation state reported by mattraxd. Only Windows
   * devices can match; `unknown` includes Windows devices that have not
   * reported yet. Other platforms never match.
   */
  activation: Schema.optional(WindowsActivationStatus),
  /**
   * JSON object of attribute key → expected value, for example
   * `{"cost_centre":"EMEA"}`. Every entry must match for a device to be
   * returned. Values are compared against the canonical stored form, so use
   * `true`/`false` for booleans and `YYYY-MM-DD` for dates. Keys must be
   * registered attributes; unknown keys are rejected.
   */
  attributes: Schema.optional(Schema.String),
  limit: Schema.optional(Schema.Number),
  offset: Schema.optional(Schema.Number),
  sort: Schema.optional(DeviceSearchSort),
  direction: Schema.optional(SortDirection),
  /**
   * Return only the fields a picker renders, skipping the per-row setup,
   * Android, attribute, OS-update and group enrichment. The response shape is
   * unchanged; an options row carries empty `groups` and no attributes. The
   * default (no view) response is untouched.
   */
  view: Schema.optional(Schema.Literals(["options"])),
});

export type DeviceSearchQuery = typeof DeviceSearchQuery.Type;

/** A device row plus its group memberships, populated by the search endpoint. */
export const DeviceSearchRow = Schema.Struct({
  ...DeviceRow.fields,
  groups: Schema.Array(DeviceGroupRelation),
  /** Always present on search rows: the table renders it as a column. */
  health: Schema.suspend(() => DeviceHealth),
});

export type DeviceSearchRow = typeof DeviceSearchRow.Type;

export const DeviceSearchResponse = Schema.Struct({
  devices: Schema.Array(DeviceSearchRow),
  total: Schema.Number,
  /**
   * Set when derived-health filtering or sorting capped the candidate set.
   * `total` and the rows then describe only the candidates that were read.
   */
  truncated: Schema.optional(Schema.Boolean),
});

export type DeviceSearchResponse = typeof DeviceSearchResponse.Type;

/**
 * A reusable device-list view saves the exact query a table URL would carry.
 *
 * The web table is still driven by the URL; applying a view writes these
 * values into search params. `limit`/`offset` are deliberately absent: the
 * view stores the page size, and a copied link still starts at page one.
 */
export const DeviceViewQuery = Schema.Struct({
  q: Schema.optional(Schema.String),
  query: Schema.optional(Schema.String),
  status: Schema.optional(DeviceStatus),
  proto: Schema.optional(DeviceProtocol),
  groupId: Schema.optional(Schema.String),
  notSeenSince: Schema.optional(Schema.String),
  staleDays: Schema.optional(Schema.Number),
  health: Schema.optional(DeviceHealthFilter),
  push: Schema.optional(Schema.Literals(["failing", "invalid"])),
  lostMode: Schema.optional(Schema.String),
  localAccount: Schema.optional(Schema.String),
  setup: Schema.optional(Schema.Literals(["awaiting", "complete"])),
  activation: Schema.optional(WindowsActivationStatus),
  attributes: Schema.optional(Schema.String),
  sort: Schema.optional(DeviceSearchSort),
  direction: Schema.optional(SortDirection),
  /** Visible table column ids, in display order. */
  columns: Schema.Array(Schema.String),
  /** Rows per page; the backend clamps this to its search maximum. */
  pageSize: Schema.optional(Schema.Number),
});

export type DeviceViewQuery = typeof DeviceViewQuery.Type;

export const DEVICE_VIEW_VISIBILITIES = ["private", "tenant"] as const;

export const DeviceViewVisibility = Schema.Literals(DEVICE_VIEW_VISIBILITIES);

export type DeviceViewVisibility = typeof DeviceViewVisibility.Type;

/**
 * Table columns the device table renders without an attribute definition.
 * Attribute columns use `attribute:<key>` and are reconciled separately.
 */
export const DEVICE_VIEW_COLUMN_IDS = [
  "name",
  "status",
  "health",
  "osUpdate",
  "platform",
  "activation",
  "serial",
  "model",
  "assetTag",
  "groups",
  "notes",
  "lastSeen",
  "enrolledAt",
] as const;

export type DeviceViewColumnId = (typeof DEVICE_VIEW_COLUMN_IDS)[number];

export const DEVICE_VIEW_DEFAULT_PAGE_SIZE = 50;

/** Mirrors the device search endpoint's maximum page size. */
export const DEVICE_VIEW_MAX_PAGE_SIZE = 200;

export const DeviceView = Schema.Struct({
  id: ViewId.schema,
  name: Schema.String,
  description: Schema.optional(Schema.NullOr(Schema.String)),
  visibility: DeviceViewVisibility,
  query: DeviceViewQuery,
  /** Missing when the owning account was deleted; the view survives. */
  createdByAccountId: Schema.optional(Schema.NullOr(AccountId.schema)),
  isOwner: Schema.Boolean,
  /** The caller's per-member default. At most one view is true. */
  isDefault: Schema.Boolean,
  createdAt: Schema.String,
  updatedAt: Schema.String,
});

export type DeviceView = typeof DeviceView.Type;

export const DeviceViewListResponse = Schema.Struct({
  views: Schema.Array(DeviceView),
});

export type DeviceViewListResponse = typeof DeviceViewListResponse.Type;

export const CreateDeviceViewRequest = Schema.Struct({
  name: Schema.String,
  description: Schema.optional(Schema.NullOr(Schema.String)),
  /** Private unless the caller can publish to the tenant. */
  visibility: Schema.optional(DeviceViewVisibility),
  query: DeviceViewQuery,
});

export type CreateDeviceViewRequest = typeof CreateDeviceViewRequest.Type;

/** Every field is optional; only the supplied fields are written. */
export const PatchDeviceViewRequest = Schema.Struct({
  name: Schema.optional(Schema.String),
  description: Schema.optional(Schema.NullOr(Schema.String)),
  visibility: Schema.optional(DeviceViewVisibility),
  query: Schema.optional(DeviceViewQuery),
});

export type PatchDeviceViewRequest = typeof PatchDeviceViewRequest.Type;

/** `viewId: null` clears the member's default and restores the built-in list. */
export const SetDefaultDeviceViewRequest = Schema.Struct({
  viewId: Schema.NullOr(ViewId.schema),
});

export type SetDefaultDeviceViewRequest = typeof SetDefaultDeviceViewRequest.Type;

/**
 * Drop references that no longer resolve so opening an old view degrades to a
 * wider result instead of an empty or failing one.
 *
 * Known sets are optional so a caller can reconcile before the group and
 * attribute lists have loaded; absent sets leave those references untouched.
 */
export type DeviceViewReconciliation = {
  query: DeviceViewQuery;
  droppedGroup: boolean;
  droppedAttributes: ReadonlyArray<string>;
  droppedColumns: ReadonlyArray<string>;
};

export const reconcileDeviceViewQuery = (
  query: DeviceViewQuery,
  known: {
    readonly groupIds?: ReadonlySet<string>;
    readonly attributeKeys?: ReadonlySet<string>;
  } = {},
): DeviceViewReconciliation => {
  const droppedAttributes: string[] = [];
  let next = query;

  if (query.groupId && known.groupIds && !known.groupIds.has(query.groupId)) {
    const { groupId: _dropped, ...rest } = next;
    next = rest;
  }

  if (query.attributes && known.attributeKeys) {
    try {
      const decoded: unknown = JSON.parse(query.attributes);
      const attributes = Schema.decodeUnknownOption(Schema.Record(Schema.String, Schema.String))(
        decoded,
      );

      if (Option.isSome(attributes)) {
        const kept: Record<string, string> = {};

        for (const [key, value] of Object.entries(attributes.value)) {
          if (known.attributeKeys.has(key)) kept[key] = value;
          else droppedAttributes.push(key);
        }

        const { attributes: _attributes, ...rest } = next;
        next = Object.keys(kept).length ? { ...rest, attributes: JSON.stringify(kept) } : rest;
      }
    } catch {
      // A malformed filter is left for the search endpoint to report; the view
      // is still readable and the rest of its settings apply.
    }
  }

  const droppedColumns: string[] = [];
  const columns = query.columns.filter((column) => {
    if (column.startsWith("attribute:")) {
      const key = column.slice("attribute:".length);

      if (!known.attributeKeys || known.attributeKeys.has(key)) return true;

      droppedColumns.push(column);

      return false;
    }

    if ((DEVICE_VIEW_COLUMN_IDS as ReadonlyArray<string>).includes(column)) return true;

    droppedColumns.push(column);

    return false;
  });

  return {
    query: { ...next, columns },
    droppedGroup: Boolean(query.groupId && known.groupIds && !known.groupIds.has(query.groupId)),
    droppedAttributes,
    droppedColumns,
  };
};

export const NodeResponse = Schema.Union([DeviceRow, GroupNode, PolicyRow]);

export type NodeResponse = typeof NodeResponse.Type;
