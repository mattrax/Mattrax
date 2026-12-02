// @vitest-environment happy-dom
import { DeviceId, GroupId } from "@mattrax/crypto";
import { QueryClient, QueryObserver } from "@tanstack/solid-query";
import { Effect, Layer } from "effect";
import { HttpClient, HttpClientResponse } from "effect/http";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { DeviceRow, DeviceSearchRow, GroupRow } from "@mattrax/enterprise-domain/client";
import { cacheEntityRows, entitySummaryPlaceholder } from "~/lib/enterprise/entity-cache";
import { enterpriseKeys } from "~/lib/enterprise/keys";
import { enterpriseQueries } from "~/lib/enterprise/queries";
import type { EnterpriseRequestContext } from "~/lib/enterprise/transport";

const tenantId = "tenant-1";

type CapturedRequest = { readonly method: string; readonly url: string };

const transportState = {
  requests: [] as Array<CapturedRequest>,
  responses: [] as Array<unknown>,
};

/** A recording HttpClient layer supplied through the query's transport seam. */
const recordingTransport = Layer.succeed(
  HttpClient.HttpClient,
  HttpClient.make((request) =>
    Effect.sync(() => {
      transportState.requests.push({ method: request.method, url: request.url });

      return HttpClientResponse.fromWeb(
        request,
        Response.json(transportState.responses.shift() ?? { status: "ok" }),
      );
    }),
  ),
);

const context: EnterpriseRequestContext = { transport: recordingTransport };

const at = "2026-06-01T12:00:00.000Z";

const deviceRow = (overrides: Partial<DeviceRow> = {}): DeviceRow => ({
  id: DeviceId.fromParam("dv_device-a"),
  proto: "apple",
  name: "Alice's MacBook",
  model: "MacBook Pro",
  modelIdentifier: "Mac14,2",
  serial: "SERIAL-A",
  status: "enrolled",
  enrolledAt: at,
  lastSeenAt: at,
  ...overrides,
});

const groupRow = (overrides: Partial<GroupRow> = {}): GroupRow => ({
  id: GroupId.fromParam("gr_group-a"),
  name: "Staff",
  kind: "manual",
  createdAt: at,
  updatedAt: at,
  ...overrides,
});

const makeClient = () =>
  new QueryClient({
    defaultOptions: {
      queries: {
        gcTime: Number.POSITIVE_INFINITY,
        retry: false,
      },
    },
  });

const deferred = <A>() => {
  let resolve!: (value: A) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<A>((resolvePromise, rejectPromise) => {
    resolve = resolvePromise;
    reject = rejectPromise;
  });

  return { promise, resolve, reject };
};

beforeEach(() => {
  transportState.requests.length = 0;
  transportState.responses.length = 0;
});

describe("entity summary cache", () => {
  it("hydrates from search rows and paints detail before the authoritative response", async () => {
    const client = makeClient();
    const row: DeviceSearchRow = {
      ...deviceRow(),
      groups: [],
      health: { level: "healthy", reasons: [], lastSeenAt: at, stale: false },
    };
    transportState.responses.push({ devices: [row], total: 1 });

    await client.fetchInfiniteQuery(
      enterpriseQueries.searchDevices(tenantId, { q: "Alice" }, context),
    );

    const detailKey = enterpriseKeys.item(tenantId, "device", row.id);
    const full = deferred<DeviceRow>();
    let detailCalls = 0;
    const queryFn = () => {
      detailCalls += 1;

      return full.promise;
    };
    const observer = new QueryObserver(client, {
      queryKey: detailKey,
      queryFn,
      placeholderData: () => entitySummaryPlaceholder(client, tenantId, "device", row.id),
      retry: false,
    });
    const unsubscribe = observer.subscribe(() => undefined);

    expect(transportState.requests).toHaveLength(1);
    expect(transportState.requests[0]?.method).toBe("GET");
    expect(new URL(transportState.requests[0]!.url, "https://dashboard.test").pathname).toBe(
      "/api/v1/tenants/tenant-1/devices/search",
    );
    expect(observer.getCurrentResult()).toMatchObject({
      status: "success",
      isPlaceholderData: true,
      data: row,
    });
    expect(detailCalls).toBe(1);
    // The partial row has its own query entry; it is never written as detail.
    expect(client.getQueryData(detailKey)).toBeUndefined();

    const authoritative = deviceRow({
      name: "Alice's Work MacBook",
      notes: "Loaded from the detail endpoint",
      actions: ["sync"],
    });
    full.resolve(authoritative);

    await vi.waitFor(
      () => {
        expect(observer.getCurrentResult()).toMatchObject({
          status: "success",
          isPlaceholderData: false,
          data: authoritative,
        });
      },
      { interval: 1 },
    );
    expect(client.getQueryData(detailKey)).toEqual(authoritative);
    expect(entitySummaryPlaceholder(client, tenantId, "device", row.id)).toEqual(row);

    unsubscribe();
    client.clear();
  });

  it("lets an authoritative permission failure replace the placeholder", async () => {
    const client = makeClient();
    const row = deviceRow();
    cacheEntityRows(client, tenantId, "device", [row]);

    const detailKey = enterpriseKeys.item(tenantId, "device", row.id);
    const observer = new QueryObserver(client, {
      queryKey: detailKey,
      queryFn: async () => {
        throw new Error("Forbidden");
      },
      placeholderData: () => entitySummaryPlaceholder(client, tenantId, "device", row.id),
      retry: false,
    });
    const unsubscribe = observer.subscribe(() => undefined);

    expect(observer.getCurrentResult()).toMatchObject({
      status: "success",
      isPlaceholderData: true,
      data: row,
    });

    await vi.waitFor(() => expect(observer.getCurrentResult().status).toBe("error"), {
      interval: 1,
    });
    expect(observer.getCurrentResult().data).toBeUndefined();
    expect(client.getQueryData(detailKey)).toBeUndefined();

    unsubscribe();
    client.clear();
  });

  it("normalises plain list rows into the same tenant/entity/id namespace", async () => {
    const client = makeClient();
    const row = groupRow();
    transportState.responses.push({ rows: [row], total: 1 });

    await client.fetchQuery(enterpriseQueries.list(tenantId, "group", undefined, context));

    expect(client.getQueryData(enterpriseKeys.entitySummary(tenantId, "group", row.id))).toEqual({
      tenantId,
      entity: "group",
      id: row.id,
      row,
    });
    expect(entitySummaryPlaceholder(client, tenantId, "group", row.id)).toEqual(row);
    expect(client.getQueryData(enterpriseKeys.item(tenantId, "group", row.id))).toBeUndefined();

    client.clear();
  });

  it("keeps identical ids isolated by tenant", () => {
    const client = makeClient();
    const first = deviceRow({ name: "Tenant one" });
    const second = deviceRow({ name: "Tenant two" });

    cacheEntityRows(client, "tenant-1", "device", [first]);
    cacheEntityRows(client, "tenant-2", "device", [second]);

    expect(enterpriseKeys.entitySummary("tenant-1", "device", first.id)).not.toEqual(
      enterpriseKeys.entitySummary("tenant-2", "device", second.id),
    );
    expect(entitySummaryPlaceholder(client, "tenant-1", "device", first.id)).toEqual(first);
    expect(entitySummaryPlaceholder(client, "tenant-2", "device", second.id)).toEqual(second);
    expect(entitySummaryPlaceholder(client, "tenant-3", "device", first.id)).toBeUndefined();

    client.clear();
  });

  it("ignores invalidated summaries until a fresh row replaces them", async () => {
    const client = makeClient();
    const row = deviceRow();
    const key = enterpriseKeys.entitySummary(tenantId, "device", row.id);
    cacheEntityRows(client, tenantId, "device", [row]);

    await client.invalidateQueries({ queryKey: key });

    expect(client.getQueryState(key)?.isInvalidated).toBe(true);
    expect(entitySummaryPlaceholder(client, tenantId, "device", row.id)).toBeUndefined();

    const fresh = deviceRow({ name: "Fresh list row" });
    cacheEntityRows(client, tenantId, "device", [fresh]);

    expect(client.getQueryState(key)?.isInvalidated).toBe(false);
    expect(entitySummaryPlaceholder(client, tenantId, "device", row.id)).toEqual(fresh);

    client.clear();
  });

  it("rejects partial rows and malformed or cross-tenant cache entries", () => {
    const client = makeClient();
    const key = enterpriseKeys.entitySummary(tenantId, "device", "device-a");

    cacheEntityRows(client, tenantId, "device", [
      { id: "device-a", name: "Missing required device fields" },
      { ...deviceRow(), id: "" },
    ]);

    expect(client.getQueryData(key)).toBeUndefined();
    expect(
      client.getQueryData(enterpriseKeys.item(tenantId, "device", "device-a")),
    ).toBeUndefined();

    client.setQueryData(key, {
      tenantId: "tenant-2",
      entity: "device",
      id: DeviceId.fromParam("dv_device-a"),
      row: deviceRow(),
    });
    expect(entitySummaryPlaceholder(client, tenantId, "device", "device-a")).toBeUndefined();

    client.setQueryData(key, {
      tenantId,
      entity: "device",
      id: DeviceId.fromParam("dv_device-a"),
      row: { id: "device-a", name: "Still partial" },
    });
    expect(entitySummaryPlaceholder(client, tenantId, "device", "device-a")).toBeUndefined();

    client.clear();
  });
});
