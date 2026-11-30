import type { RouteParam } from "./transport";
import { enterpriseKeys, keyTenant } from "./keys";
import type { QueryClient } from "@tanstack/solid-query";
import { Schema } from "effect";
import { DeviceRow, GroupRow, PolicyRow } from "@mattrax/enterprise-domain/client";
import type { Entity, RowFor } from "@mattrax/enterprise-domain/client";

export type EntitySummary<E extends Entity = Entity> = {
  readonly tenantId: string;
  readonly entity: E;
  readonly id: string;
  readonly row: RowFor<E>;
};

type EntitySummaryQueryCache = Pick<QueryClient, "getQueryData" | "getQueryState" | "setQueryData">;

const isEntityRow = <E extends Entity>(entity: E, value: unknown): value is RowFor<E> => {
  // SAFETY: each branch validates against the schema selected by `entity`, so
  // the predicate is exactly the conditional `RowFor<E>` mapping.
  switch (entity) {
    case "device":
      return Schema.is(DeviceRow)(value);
    case "group":
      return Schema.is(GroupRow)(value);
    case "policy":
      return Schema.is(PolicyRow)(value);
  }
};

/** Cache only complete row shapes, under an identity separate from detail data. */
export const cacheEntityRows = <E extends Entity>(
  queryClient: EntitySummaryQueryCache,
  tenantId: RouteParam,
  entity: E,
  rows: readonly unknown[],
): void => {
  const tenant = keyTenant(tenantId);

  if (!tenant) return;

  for (const value of rows) {
    if (!isEntityRow(entity, value) || value.id.length === 0) continue;

    const summary: EntitySummary<E> = {
      tenantId: tenant,
      entity,
      id: value.id,
      // Detach the top-level row from the list response. Nested values are
      // immutable domain data and are never written to by summary consumers.
      row: { ...value },
    };

    queryClient.setQueryData(enterpriseKeys.entitySummary(tenant, entity, value.id), summary);
  }
};

/**
 * Read a summary for a detail query's `placeholderData`. Invalidated summaries
 * are ignored until a fresh list/search response replaces them, and the stored
 * identity is rechecked so a malformed or cross-tenant entry is never rendered.
 */
export const entitySummaryPlaceholder = <E extends Entity>(
  queryClient: EntitySummaryQueryCache,
  tenantId: RouteParam,
  entity: E,
  id: RouteParam,
): RowFor<E> | undefined => {
  const tenant = keyTenant(tenantId);

  if (!tenant || !id) return undefined;

  const queryKey = enterpriseKeys.entitySummary(tenant, entity, id);

  if (queryClient.getQueryState(queryKey)?.isInvalidated) return undefined;

  const summary = queryClient.getQueryData<EntitySummary<E>>(queryKey);

  if (
    !summary ||
    summary.tenantId !== tenant ||
    summary.entity !== entity ||
    summary.id !== id ||
    !isEntityRow(entity, summary.row) ||
    summary.row.id !== id
  )
    return undefined;

  return summary.row;
};

