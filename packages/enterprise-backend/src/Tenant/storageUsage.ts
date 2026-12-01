import { Effect } from "effect";
import { R2 } from "@mattrax/enterprise-core";
import type {
  StorageCategory,
  StorageCategoryId,
  StorageObject,
  StorageUsageResponse,
} from "@mattrax/enterprise-domain";
import { tenantObjectPrefixes } from "./tenantTeardown.ts";

const PAGE_SIZE = 1_000;

/**
 * A settings read must stay responsive. This caps a scan at 20 pages; a tenant
 * beyond it sees the first 20,000 objects and a truncated flag rather than a
 * request that never finishes.
 */
export const STORAGE_SCAN_MAX_OBJECTS = 20_000;

const LARGEST_LIMIT = 8;
const GROWTH_WINDOW_MS = 30 * 24 * 60 * 60 * 1_000;

/** How long a completed scan is served without touching the bucket again. */
export const STORAGE_USAGE_CACHE_TTL_MS = 60_000;

const DEFAULT_CACHE_MAX_TENANTS = 1_000;

const categoryForPrefix = (prefix: string): StorageCategoryId => {
  if (prefix.startsWith("a/")) return "applications";
  if (prefix.startsWith("p/")) return "policies";
  if (prefix.startsWith("handovers/")) return "handovers";

  return "backups";
};

const categories: ReadonlyArray<{ id: StorageCategoryId; label: string }> = [
  { id: "applications", label: "Applications" },
  { id: "policies", label: "Policy packages" },
  { id: "backups", label: "Backups" },
  { id: "handovers", label: "Handover archives" },
];

type Totals = {
  bytes: number;
  objects: number;
  growthBytes: number;
  growthObjects: number;
};

const emptyTotals = (): Totals => ({ bytes: 0, objects: 0, growthBytes: 0, growthObjects: 0 });

export type StorageUsageCacheOptions = {
  /** Age at which a scan is recomputed. Defaults to STORAGE_USAGE_CACHE_TTL_MS. */
  readonly ttlMs?: number;
  /** Oldest-tenant eviction threshold. Defaults to 1,000 tenants. */
  readonly maxTenants?: number;
};

/**
 * Process-local cache of completed storage scans.
 *
 * The settings page is opened well before a background scan could finish, so a
 * scan result is reused for a short window instead of repeating up to 20 R2
 * list calls per visit. The response's computedAt is the scan time, which is
 * what the dashboard shows as the snapshot age, so a served snapshot is never
 * mistaken for a fresh one.
 *
 * The cache is per service instance (not a module global) so tests and multiple
 * deployments cannot observe each other's bucket contents.
 */
export class StorageUsageCache {
  private readonly entries = new Map<string, { usage: StorageUsageResponse; storedAt: number }>();
  private readonly ttlMs: number;
  private readonly maxTenants: number;

  constructor(options: StorageUsageCacheOptions = {}) {
    this.ttlMs =
      options.ttlMs !== undefined && Number.isFinite(options.ttlMs) && options.ttlMs >= 0
        ? options.ttlMs
        : STORAGE_USAGE_CACHE_TTL_MS;
    this.maxTenants =
      options.maxTenants !== undefined && options.maxTenants > 0
        ? Math.floor(options.maxTenants)
        : DEFAULT_CACHE_MAX_TENANTS;
  }

  get(organizationId: string, now: Date = new Date()): StorageUsageResponse | undefined {
    const entry = this.entries.get(organizationId);

    if (!entry) return undefined;

    if (now.getTime() - entry.storedAt >= this.ttlMs) {
      this.entries.delete(organizationId);

      return undefined;
    }

    // Refresh insertion order so the eviction policy stays least-recently-used.
    this.entries.delete(organizationId);
    this.entries.set(organizationId, entry);

    return entry.usage;
  }

  set(organizationId: string, usage: StorageUsageResponse, now: Date = new Date()): void {
    this.entries.delete(organizationId);
    this.entries.set(organizationId, { usage, storedAt: now.getTime() });

    while (this.entries.size > this.maxTenants) {
      const oldest = this.entries.keys().next().value;

      if (oldest === undefined) break;

      this.entries.delete(oldest);
    }
  }

  clear(): void {
    this.entries.clear();
  }
}

/** Ascending by size, then upload time: the first entry is the weakest of the top few. */
const compareLargest = (left: StorageObject, right: StorageObject) =>
  left.bytes - right.bytes || left.uploadedAt.localeCompare(right.uploadedAt);

/**
 * Keep only the largest LARGEST_LIMIT objects while scanning.
 *
 * A tenant can hold tens of thousands of objects; materialising all of them
 * only to sort and slice eight is the allocation this avoids.
 */
const offerLargest = (largest: StorageObject[], object: StorageObject) => {
  if (largest.length < LARGEST_LIMIT) {
    largest.push(object);
    largest.sort(compareLargest);

    return;
  }

  if (compareLargest(object, largest[0]!) <= 0) return;

  largest[0] = object;
  largest.sort(compareLargest);
};

/**
 * Sum the tenant's R2 objects by category and collect the largest few. Keys
 * live under the prefixes owned by the tenant, so listing never touches another
 * tenant's data or the readiness probe.
 */
export const collectTenantStorageUsage = (
  organizationId: string,
  now: Date = new Date(),
  cache?: StorageUsageCache,
): Effect.Effect<StorageUsageResponse, unknown, R2> =>
  Effect.gen(function* () {
    const cached = cache?.get(organizationId, now);

    if (cached) return cached;

    const bucket = yield* R2;
    const totals = new Map<StorageCategoryId, Totals>(
      categories.map((category) => [category.id, emptyTotals()]),
    );
    const largest: StorageObject[] = [];
    let scanned = 0;
    let truncated = false;

    const growthCutoff = now.getTime() - GROWTH_WINDOW_MS;

    scan: for (const prefix of tenantObjectPrefixes(organizationId)) {
      const category = categoryForPrefix(prefix);
      const categoryTotals = totals.get(category)!;
      let cursor: string | undefined;

      do {
        const page = yield* bucket.list({
          prefix,
          cursor,
          limit: PAGE_SIZE,
          include: ["customMetadata"],
        });

        for (const object of page.objects) {
          const uploaded = new Date(object.uploaded);
          const recent = !Number.isNaN(uploaded.getTime()) && uploaded.getTime() >= growthCutoff;
          const fileName = object.customMetadata?.fileName?.trim();

          categoryTotals.bytes += object.size;
          categoryTotals.objects += 1;
          scanned += 1;

          if (recent) {
            categoryTotals.growthBytes += object.size;
            categoryTotals.growthObjects += 1;
          }

          offerLargest(largest, {
            key: object.key,
            ...(fileName ? { fileName } : {}),
            category,
            bytes: object.size,
            uploadedAt: uploaded.toISOString(),
          });

          if (scanned >= STORAGE_SCAN_MAX_OBJECTS) {
            truncated = true;
            break scan;
          }
        }

        cursor = page.truncated ? page.cursor : undefined;
      } while (cursor);
    }

    const summaries: StorageCategory[] = categories.map(({ id, label }) => ({
      id,
      label,
      ...totals.get(id)!,
    }));

    const usage: StorageUsageResponse = {
      usedBytes: summaries.reduce((sum, category) => sum + category.bytes, 0),
      objectCount: scanned,
      categories: summaries,
      largest: [...largest].reverse(),
      truncated,
      computedAt: now.toISOString(),
    };

    cache?.set(organizationId, usage, now);

    return usage;
  });
