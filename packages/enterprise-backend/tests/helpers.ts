import { Effect, Schema } from "effect";
import type { HttpClient } from "effect/http";
import { HttpClientTest } from "./httpClient.js";
import type { HttpServerRequest } from "effect/http";
import { R2 } from "@mattrax/enterprise-core";
import type { R2Bucket } from "@mattrax/enterprise-core";
import { isTable } from "drizzle-orm/table";
import type { Table } from "drizzle-orm/table";
import { createEnterpriseSchema } from "../src/schema.ts";
import type { EnterpriseDb, EnterpriseOrganization } from "../src/schema.ts";

export const schema = createEnterpriseSchema();

export const makeOrganization = (
  input: Partial<EnterpriseOrganization> & Pick<EnterpriseOrganization, "id" | "name" | "slug">,
): EnterpriseOrganization => {
  const now = new Date("2026-01-01T00:00:00.000Z");

  return {
    logo: null,
    displayName: null,
    supportEmail: null,
    brandColor: null,
    metadata: null,
    requireMfa: false,
    scriptsEnabled: true,
    selfServiceEnabled: false,
    selfServiceIntro: null,
    selfServiceSupportUrl: null,
    selfServiceLinks: null,
    localAccountHealthEnabled: true,
    appleWatchEnrollmentEnabled: false,
    localAdminRotationDays: null,
    appStoreRegion: null,
    autoUnlinkUnavailableApplications: false,
    applicationUsageEnabled: true,
    applicationUsageRetentionDays: 365,
    billingPlan: null,
    billingStatus: null,
    billingEntitlementRevision: 0,
    onboardingFollowUpSentAt: null,
    createdAt: now,
    updatedAt: now,
    ...input,
  };
};

/**
 * A value the fake store holds for one column: the scalars, dates and nested
 * rows the production schema writes.
 */
type RowValue =
  | string
  | number
  | boolean
  | bigint
  | Date
  | null
  | undefined
  | RowValue[]
  | ReadonlyArray<RowValue>
  | Row;

export type Row = { [column: string]: RowValue };

export type Store = Record<string, Row[]>;

type DrizzleTable = Table;

const isDrizzleTable = (value: unknown): value is DrizzleTable => isTable(value);

/**
 * Every schema column, keyed by its drizzle column object so a compiled SQL
 * fragment's column can be traced back to the property name the rows use.
 */
const columnKeys = new WeakMap<object, string>();

// oxlint-disable-next-line quality/no-chained-type-assertions -- Entries are filtered by the runtime table predicate immediately above.
export const defaultTables = Object.fromEntries(
  Object.entries(schema).filter(([, value]) => isDrizzleTable(value)),
) as unknown as Record<string, DrizzleTable>;

for (const table of Object.values(defaultTables)) {
  for (const [key, column] of Object.entries(table)) {
    if (column && typeof column === "object") columnKeys.set(column, key);
  }
}

export type TestDb = EnterpriseDb & {
  readonly store: Record<string, any[]>;
  readonly query: any;
  /** Fail the next matching write so transaction rollback is observable. */
  failNextWrite: (operation: WriteOperation, table: string, error?: Error) => TestDb;
};

const tableSymbol = (description: string) => (value: DrizzleTable) =>
  Object.getOwnPropertySymbols(value).find((symbol) => symbol.description === description)!;

const nameSymbol = tableSymbol("drizzle:Name");

const tableName = (table: DrizzleTable): string => {
  const key = nameSymbol(table);
  const descriptor =
    Object.getOwnPropertyDescriptor(table, key) ??
    Object.getOwnPropertyDescriptor(Object.getPrototypeOf(table), key);

  return String(descriptor?.value);
};

const columnName = (column: any): string => column?.name;

const columnTable = (column: any) => tableName(column?.table);

/** A drizzle column chunk embedded in a compiled condition. */
type ColumnChunk = { readonly table: any; readonly name: string };

const isColumnChunk = (chunk: any): chunk is ColumnChunk =>
  chunk?.table != null && Schema.is(Schema.String)(chunk.name);

const flattenChunks = (value: any): any[] => {
  if (!value?.queryChunks) return [value];

  return value.queryChunks.flatMap((chunk: any) => flattenChunks(chunk));
};

const collectPredicates = (condition: any): Array<(row: Row) => boolean> => {
  if (!condition?.queryChunks) return [];
  const chunks = flattenChunks(condition);
  const predicates: Array<(row: Row) => boolean> = [];

  for (let index = 0; index < chunks.length; index++) {
    const chunk = chunks[index];

    if (isColumnChunk(chunk)) {
      const op = chunks[index + 1]?.value?.join?.("") ?? "";
      const param = chunks[index + 2];
      const key = `${columnTable(chunk)}.${columnName(chunk)}`;
      const fallback = columnName(chunk);

      if (op.includes(" = ") && "value" in param)
        predicates.push((row) => (key in row ? row[key] : row[fallback]) === param.value);

      if (op.toLowerCase().includes(" is not null"))
        predicates.push((row) => (key in row ? row[key] : row[fallback]) != null);

      if (op.toLowerCase().includes(" is null"))
        predicates.push((row) => (key in row ? row[key] : row[fallback]) == null);
    }
  }

  return predicates;
};

const queryFor = (condition: any) =>
  condition?.toQuery?.({
    casing: { getColumnCasing: (column: any) => column.name },
    escapeName: (name: string) => `"${name}"`,
    escapeParam: (index: number) => `$${index + 1}`,
    escapeString: (value: string) => `'${value}'`,
  });

const camel = (value: string) =>
  value.replaceAll(/_([a-z])/g, (_, letter: string) => letter.toUpperCase());

/** Values the fake orders and compares: everything normalises to one of these. */
type Comparable = number | string;

const comparable = (value: RowValue): Comparable => {
  if (value instanceof Date) return value.getTime();

  // Drizzle serialises `datetime` parameters as SQL strings rather than Date
  // objects, so normalise date-looking strings before relational compares.
  if (Schema.is(Schema.String)(value) && /^\d{4}-\d{2}-\d{2}/.test(value)) {
    const parsed = Date.parse(value.replace(" ", "T") + "Z");

    if (Number.isFinite(parsed)) return parsed;
  }

  if (value == null) return "";

  return Schema.is(Schema.Number)(value) ? value : String(value);
};

/** Order two normalised values, treating mixed types as text. */
const compareComparable = (left: Comparable, right: Comparable): number => {
  if (left === right) return 0;

  if (Schema.is(Schema.Number)(left) && Schema.is(Schema.Number)(right))
    return left < right ? -1 : 1;

  return String(left) < String(right) ? -1 : 1;
};

/** Split on a connector that appears outside parentheses/quotes. */
const splitTopLevel = (sql: string, connector: string): string[] => {
  const parts: string[] = [];
  let depth = 0;
  let quoted = false;
  let start = 0;

  for (let index = 0; index < sql.length; index++) {
    const character = sql[index];

    if (character === '"') quoted = !quoted;
    else if (!quoted && character === "(") depth++;
    else if (!quoted && character === ")") depth--;
    else if (!quoted && depth === 0 && sql.startsWith(connector, index)) {
      parts.push(sql.slice(start, index));
      start = index + connector.length;
      index += connector.length - 1;
    }
  }

  parts.push(sql.slice(start));

  return parts;
};

const stripOuterParens = (sql: string) => {
  let value = sql.trim();

  while (value.startsWith("(") && value.endsWith(")")) {
    let depth = 0;
    let closesAtEnd = false;

    for (let index = 0; index < value.length; index++) {
      const character = value[index];

      if (character === "(") depth++;
      else if (character === ")") {
        depth--;

        if (depth === 0) {
          closesAtEnd = index === value.length - 1;
          break;
        }
      }
    }

    if (!closesAtEnd) break;
    value = value.slice(1, -1).trim();
  }

  return value;
};

const escapeRegex = (value: string) => value.replaceAll(/[.*+?^${}()|[\]\\]/g, String.raw`\$&`);

const likeRegex = (pattern: string) => {
  let source = "^";

  for (let index = 0; index < pattern.length; index++) {
    const character = pattern[index];

    if (character === "\\" && index + 1 < pattern.length) {
      source += escapeRegex(pattern[++index]);
    } else if (character === "%") source += ".*";
    else if (character === "_") source += ".";
    else source += escapeRegex(character);
  }

  return new RegExp(`${source}$`, "i");
};

const rowValue = (row: Row, table: string | undefined, column: string) => {
  const name = camel(column);
  const key = table ? `${table}.${name}` : name;

  return key in row ? row[key] : (row[column] ?? row[name]);
};

const matchesLeaf = (sql: string, params: any[], row: Row): boolean => {
  const isNotNull = sql.match(/^(?:"([^"]+)"\.)?"([^"]+)"\s+is\s+not\s+null$/i);

  if (isNotNull) return rowValue(row, isNotNull[1], isNotNull[2]) != null;

  const isNull = sql.match(/^(?:"([^"]+)"\.)?"([^"]+)"\s+is\s+null$/i);

  if (isNull) return rowValue(row, isNull[1], isNull[2]) == null;

  const inList = sql.match(/^(?:"([^"]+)"\.)?"([^"]+)"\s+in\s+\(([^)]*)\)$/i);

  if (inList) {
    const values = [...inList[3].matchAll(/\$(\d+)/g)].map((match) => params[Number(match[1]) - 1]);

    return values.includes(rowValue(row, inList[1], inList[2]));
  }

  // Column-to-column comparison, as a join's ON clause renders it.
  const columnComparison = sql.match(
    /^(?:"([^"]+)"\.)?"([^"]+)"\s*(=|<>|!=)\s*(?:"([^"]+)"\.)?"([^"]+)"$/i,
  );

  if (columnComparison) {
    const left = rowValue(row, columnComparison[1], columnComparison[2]);
    const right = rowValue(row, columnComparison[4], columnComparison[5]);

    // SQL comparisons against NULL are never true.
    if (left == null || right == null) return false;

    const equal = compareComparable(comparable(left), comparable(right)) === 0;

    return columnComparison[3] === "=" ? equal : !equal;
  }

  const comparison = sql.match(/^(?:"([^"]+)"\.)?"([^"]+)"\s*(<=|>=|<|>|=|like)\s*\$(\d+)$/i);

  // Unknown leaf (e.g. a generated literal): do not exclude the row.
  if (!comparison) return true;
  const actual = rowValue(row, comparison[1], comparison[2]);
  const operator = comparison[3].toLowerCase();
  const expected = params[Number(comparison[4]) - 1];

  if (operator === "=") {
    if (actual === expected) return true;

    // Drizzle serialises datetime parameters, so a conditional update that
    // compares a stored Date with the same instant needs semantic equality.
    if (actual instanceof Date || expected instanceof Date)
      return compareComparable(comparable(actual), comparable(expected)) === 0;

    return false;
  }

  if (operator === "like")
    return actual != null && likeRegex(String(expected)).test(String(actual));
  const order = compareComparable(comparable(actual), comparable(expected));

  if (operator === "<") return order < 0;

  if (operator === "<=") return order <= 0;

  if (operator === ">") return order > 0;

  return order >= 0;
};

const matchesSql = (sql: string, params: any[], row: Row): boolean => {
  const text = stripOuterParens(sql);

  if (!text) return true;
  const orParts = splitTopLevel(text, " or ");

  if (orParts.length > 1) return orParts.some((part) => matchesSql(part, params, row));
  const andParts = splitTopLevel(text, " and ");
  if (andParts.length > 1) return andParts.every((part) => matchesSql(part, params, row));

  return matchesLeaf(text, params, row);
};

const matchesQuery = (condition: any, row: Row) => {
  const query = queryFor(condition);

  if (!query) return true;

  return matchesSql(query.sql, query.params, row);
};

/**
 * The two filter shapes the fake understands. `Schema.Any` keeps arbitrary
 * column values (dates included) comparable, matching the production operators.
 */
const FieldFilter = Schema.Struct({
  isNull: Schema.optional(Schema.Any),
  eq: Schema.optional(Schema.Any),
});

const matchesFieldFilter = (filter: RowValue, value: RowValue): boolean => {
  if (Schema.is(FieldFilter)(filter)) {
    if ("isNull" in filter) return value == null;

    if ("eq" in filter) return value === filter.eq;
  }

  return value === filter;
};

const matchesObject = (condition: Row, row: Row): boolean =>
  Object.entries(condition).every(([key, filter]) => {
    const value = key in row ? row[key] : row[camel(key)];

    return matchesFieldFilter(filter, value);
  });

/** Any plain object: an untyped condition is read as a column-to-filter map. */
const isConditionObject = Schema.is(Schema.Record(Schema.String, Schema.Any));

const matches = (condition: any, row: Row) => {
  if (condition === undefined) return true;

  if (queryFor(condition)) return matchesQuery(condition, row);

  if (isConditionObject(condition) && !("queryChunks" in condition)) {
    return matchesObject(condition, row);
  }

  return collectPredicates(condition).every((predicate) => predicate(row));
};

const project = (fields: any, row: Row) => {
  if (!fields) return unprefix(row);

  return Object.fromEntries(
    Object.keys(fields).map((key) => {
      const field = fields[key];

      // A whole table selected as a named field (`{ member: schema.member }`)
      // is projected as an unprefixed row so callers get a nested object.
      const nested = field?.table ? undefined : tableName(field);

      if (nested) {
        const prefix = `${nested}.`;
        const entries = Object.entries(row)
          .filter(([name]) => name.startsWith(prefix))
          .map(([name, value]) => [name.slice(prefix.length), value]);

        return [key, entries.length === 0 ? undefined : Object.fromEntries(entries)];
      }

      if (field?.table) {
        const prefixed = `${columnTable(field)}.${columnName(field)}`;
        const column = columnName(field);
        const camelPrefixed = `${columnTable(field)}.${camel(column)}`;

        const candidates = [prefixed, camelPrefixed, column, camel(column)];
        const match = candidates.find((candidate) => candidate in row);

        return [key, match === undefined ? undefined : row[match]];
      }

      if (key === "value") return [key, row.value ?? 0];

      return [key, row[key]];
    }),
  );
};

/**
 * Evaluate the aggregate surface grouped summaries use. `queryFor` renders a
 * drizzle `count()` to the same SQL the production builder sends, and the fake
 * derives the value from the bucket instead of reading a stored column.
 */
const aggregateValue = (field: any, rows: Row[]): RowValue | undefined => {
  const query = queryFor(field);
  const sql = query?.sql?.trim();

  if (!sql) return undefined;
  if (/^count\(\*\)$/i.test(sql)) return rows.length;

  const distinct = /^count\(distinct\s+"([^"]+)"\."([^"]+)"\)$/i.exec(sql);

  if (distinct)
    return new Set(rows.map((row) => comparable(rowValue(row, distinct[1], distinct[2])))).size;

  // Grouped summaries also use max() for a name/last-day and sum() for active
  // seconds. Evaluate them over the bucket so the fake matches production.
  const aggregate = /^(max|min|sum)\(\s*"([^"]+)"\."([^"]+)"\s*\)$/i.exec(sql);

  if (!aggregate) return undefined;

  const values = rows.flatMap((row) => {
    const value = rowValue(row, aggregate[2]!, aggregate[3]!);

    return value === undefined || value === null ? [] : [value];
  });

  if (aggregate[1]!.toLowerCase() === "sum") {
    if (values.length === 0) return 0;

    return values.reduce<number>((total, value) => total + Number(value ?? 0), 0);
  }

  if (values.length === 0) return undefined;

  const sorted = values.map(comparable).sort();

  return aggregate[1]!.toLowerCase() === "max" ? sorted.at(-1) : sorted[0];
};

const prefix = (table: string, row: Row) =>
  Object.fromEntries(Object.entries(row).map(([key, value]) => [`${table}.${key}`, value]));

const unprefix = (row: Row) =>
  Object.fromEntries(
    Object.entries(row).map(([key, value]) => [
      key.includes(".") ? key.split(".").at(-1)! : key,
      value,
    ]),
  );

/** Observer for one executed select, used to prove a query stayed bounded. */
export type SelectObserver = (table: string, rows: Row[]) => void;

class SelectBuilder {
  private readonly store: Store;
  private readonly fields?: any;
  private readonly observe?: SelectObserver;
  private table = "";
  private joined?: string;
  private joinCondition?: any;
  private joinKind: "inner" | "left" = "inner";
  private condition: any;
  private limitCount?: number;
  private offsetCount?: number;
  private order: Array<{ table: string; name: string; descending: boolean }> = [];
  private group: Array<{ table: string; name: string }> = [];

  constructor(store: Store, fields?: any, observe?: SelectObserver) {
    this.store = store;
    this.fields = fields;
    this.observe = observe;
  }

  from(table: any) {
    this.table = tableName(table);

    return this;
  }

  innerJoin(table: any, condition?: any) {
    this.joined = tableName(table);
    this.joinCondition = condition;
    this.joinKind = "inner";

    return this;
  }

  leftJoin(table: any, condition?: any) {
    this.joined = tableName(table);
    this.joinCondition = condition;
    this.joinKind = "left";

    return this;
  }

  where(condition: any) {
    this.condition = condition;

    return this;
  }

  orderBy(...columns: any[]) {
    this.order = columns.flatMap((column) => {
      const chunks = flattenChunks(column);

      const found = chunks.find(isColumnChunk);

      if (!found) return [];

      const descending = chunks.some(
        (chunk) =>
          Schema.is(Schema.String)(chunk?.value) && chunk.value.toLowerCase().trim() === "desc",
      );

      return [{ table: columnTable(found), name: found.name, descending }];
    });

    return this;
  }

  groupBy(...columns: any[]) {
    this.group = columns.flatMap((column) => {
      const found = flattenChunks(column).find(isColumnChunk);

      return found ? [{ table: columnTable(found), name: found.name }] : [];
    });

    return this;
  }

  limit(count: number) {
    this.limitCount = count;

    return this;
  }

  /** Row locks are a no-op in the fake; the store is single-threaded. */
  for(_strength: string) {
    return this;
  }

  offset(count: number) {
    this.offsetCount = count;

    return this;
  }

  /** Aggregate a bucket of rows for `groupBy`, keeping plain selected columns. */
  private projectGrouped(rows: Row[]) {
    const projected = project(this.fields, rows[0]);

    if (!this.fields) return projected;

    for (const key of Object.keys(this.fields)) {
      const aggregate = aggregateValue(this.fields[key], rows);

      if (aggregate !== undefined) projected[key] = aggregate;
    }

    return projected;
  }

  private execute() {
    let rows: Row[];
    const singleCount =
      this.group.length === 0 &&
      this.fields &&
      "value" in this.fields &&
      Object.keys(this.fields).length === 1;

    if (singleCount) {
      rows = [
        {
          value: (this.store[this.table] ?? []).filter((row) => matches(this.condition, row))
            .length,
        },
      ];
    } else if (this.joined) {
      rows = this.joinRows().filter((row) => matches(this.condition, row));
    } else {
      rows = (this.store[this.table] ?? []).filter((row) => matches(this.condition, row));
    }

    if (this.group.length > 0) {
      const buckets = new Map<string, Row[]>();

      for (const row of rows) {
        const key = JSON.stringify(
          this.group.map((column) => comparable(rowValue(row, column.table, column.name))),
        );

        const bucket = buckets.get(key) ?? [];

        bucket.push(row);
        buckets.set(key, bucket);
      }

      rows = [...buckets.values()].map((bucket) => this.projectGrouped(bucket));
    } else if (!singleCount) {
      rows = rows.map((row) => project(this.fields, row));
    }

    if (this.order.length > 0)
      rows = [...rows].sort((left, right) => {
        for (const key of this.order) {
          const compared = compareComparable(
            comparable(rowValue(left, key.table, key.name)),
            comparable(rowValue(right, key.table, key.name)),
          );

          if (compared === 0) continue;

          return key.descending ? -compared : compared;
        }

        return 0;
      });
    const start = this.offsetCount ?? 0;
    const sliced = start > 0 ? rows.slice(start) : rows;
    const result = this.limitCount === undefined ? sliced : sliced.slice(0, this.limitCount);

    this.observe?.(this.table, result);

    return result;
  }

  [Symbol.iterator]() {
    return Effect.sync(() => this.execute())[Symbol.iterator]();
  }

  /** Allow `select(...).pipe(Effect.mapError(...))`, as Drizzle's builder does. */
  pipe(...operators: Array<(value: any) => any>) {
    let value: any = Effect.sync(() => this.execute());

    for (const operator of operators) value = operator(value);

    return value;
  }

  private joinRows() {
    const left = this.store[this.table] ?? [];
    const right = this.store[this.joined!] ?? [];
    const rows: Row[] = [];

    for (const a of left) {
      let matched = false;

      for (const b of right) {
        const joined = { ...prefix(this.table, a), ...prefix(this.joined!, b) };
        // Callers that predate explicit ON clauses rely on the fixed
        // membership/account links this fake was built around.
        const legacyMatch =
          this.joinCondition === undefined &&
          ((this.table === "member" &&
            this.joined === "organization" &&
            a.organizationId === b.id) ||
            (this.table === "member" && this.joined === "account" && a.accountId === b.id) ||
            (this.table === "account" && this.joined === "member" && b.accountId === a.id));

        if (this.joinCondition === undefined ? legacyMatch : matches(this.joinCondition, joined)) {
          rows.push(joined);
          matched = true;
        }
      }

      if (!matched && this.joinKind === "left") rows.push(prefix(this.table, a));
    }

    return rows;
  }
}

type ConflictConfig = {
  readonly target?: { readonly name?: string } | ReadonlyArray<{ readonly name?: string }>;
  readonly set?: Row;
};

type WriteOperation = "insert" | "update" | "delete";

/** Returns an error to raise instead of performing the write. */
type BeforeWrite = (operation: WriteOperation, table: string) => Error | undefined;

/**
 * Unique columns for the tables whose `INSERT … ON DUPLICATE KEY UPDATE` the
 * fake must model. A MySQL upsert has no conflict target, so the columns come
 * from the schema rather than the query.
 */
const UNIQUE_COLUMNS = new Map<string, ReadonlyArray<string>>([
  // The audit fold's nullable unique key; null rows never conflict.
  ["audit_log", ["coalesceKey"]],
  // Tenant-scoped primary keys used by the provider inventory syncs.
  ["abm_device", ["organizationId", "serial"]],
  ["vpp_asset", ["organizationId", "adamId"]],
  ["autopilot_device", ["organizationId", "serial"]],
  ["autopilot_sync", ["organizationId"]],
  // Agent state is one row per device and product inventory is keyed by
  // (device, product); both upsert in production MySQL.
  ["security_agent", ["deviceId"]],
  ["security_agent_product", ["deviceId", "productId"]],
  // Directory sync upserts a page by primary key.
  ["user", ["id"]],
  ["user_group", ["id"]],
]);

const conflictColumns = (target: ConflictConfig["target"]): string[] => {
  if (!target) return [];

  return (Array.isArray(target) ? target : [target])
    .map((column) => column?.name)
    .filter((name): name is string => typeof name === "string");
};

class InsertBuilder {
  private readonly store: Store;
  private readonly table: string;
  private readonly beforeWrite: BeforeWrite;
  private rows: Row[] = [];

  constructor(store: Store, table: string, beforeWrite: BeforeWrite) {
    this.store = store;
    this.table = table;
    this.beforeWrite = beforeWrite;
  }

  values(value: Row | Row[]) {
    const failure = this.beforeWrite("insert", this.table);

    if (failure) throw failure;

    this.rows = Array.isArray(value) ? value : [value];
    this.rows = this.rows.map((row) => ({ ...row }));
    this.store[this.table].push(...this.rows);

    return this;
  }

  ignore() {
    return this;
  }

  onConflictDoNothing(config: ConflictConfig = {}) {
    const columns = conflictColumns(config.target);
    const inserted = new Set(this.rows);

    if (columns.length === 0) return this;

    this.store[this.table] = this.store[this.table].filter((row) => {
      if (!inserted.has(row)) return true;

      return !this.store[this.table].some(
        (other) => other !== row && columns.every((column) => other[column] === row[column]),
      );
    });
    this.rows = this.rows.filter((row) => this.store[this.table].includes(row));

    return this;
  }

  onDuplicateKeyUpdate(config: ConflictConfig) {
    return this.upsert(config, [...(UNIQUE_COLUMNS.get(this.table) ?? [])]);
  }

  onConflictDoUpdate(config: ConflictConfig) {
    return this.upsert(config, conflictColumns(config.target));
  }

  private upsert(config: ConflictConfig, columns: ReadonlyArray<string>) {
    const set = config.set ?? {};

    if (columns.length === 0) return this;

    const inserted = new Set(this.rows);

    for (const row of this.rows) {
      if (columns.some((column) => row[column] == null)) continue;

      const existing = this.store[this.table].find(
        (other) => !inserted.has(other) && columns.every((column) => other[column] === row[column]),
      );

      if (!existing) continue;

      for (const [key, value] of Object.entries(set)) {
        if (value === undefined) continue;

        existing[key] = resolveSqlValue(value, existing, key, row);
      }

      this.store[this.table] = this.store[this.table].filter((other) => other !== row);
    }
    this.rows = this.rows.filter((row) => this.store[this.table].includes(row));

    return this;
  }

  returning(_fields?: Row) {
    return this;
  }

  [Symbol.iterator]() {
    return Effect.succeed(this.rows)[Symbol.iterator]();
  }
}

/** The JSON object stored in a `json` column (or an empty one). */
const jsonObject = (value: RowValue | undefined): Row =>
  value && typeof value === "object" && !Array.isArray(value) && !(value instanceof Date)
    ? (value as Row)
    : {};

/** The column inside a `values(\`table\`.\`column\`)` upsert expression. */
const valuesColumn = (chunks: ReadonlyArray<unknown>): ColumnChunk | undefined => {
  const text = chunks
    .map((chunk) => {
      if (isColumnChunk(chunk)) return "";

      const literal = (chunk as { readonly value?: unknown }).value;

      if (typeof literal === "string") return literal;

      return Array.isArray(literal) ? literal.join("") : "";
    })
    .join("");

  if (!/^\s*values\(\s*\)\s*$/i.test(text)) return undefined;

  return chunks.find(isColumnChunk);
};

/**
 * Resolve the SQL expressions used in `set`: the billing arithmetic, the
 * check-in fold's `json_set` (increment `checkIns`, advance `lastSeenAt`) and
 * MySQL's `values(column)` in a multi-row upsert. `incoming` is the row the
 * upsert tried to insert.
 */
const resolveSqlValue = (
  value: RowValue | undefined,
  row: Row,
  fallbackKey: string,
  incoming?: Row,
): RowValue | undefined => {
  if (value === null || typeof value !== "object" || Array.isArray(value) || value instanceof Date)
    return value;

  const chunks = (value as { readonly queryChunks?: ReadonlyArray<unknown> }).queryChunks;

  if (!chunks) return value;

  // MySQL's VALUES(column) in an upsert resolves to the row the statement tried
  // to insert, which is the value the incoming row carries here.
  const insertedColumn = valuesColumn(chunks);

  if (insertedColumn) {
    // The statement's values objects are keyed by the schema property name, so
    // map the referenced column back to that key before reading the row.
    const key = columnKeys.get(insertedColumn) ?? columnName(insertedColumn);

    return incoming?.[key];
  }

  const text = chunks
    .map((chunk) => {
      if (isColumnChunk(chunk)) return "";

      const literal = (chunk as { readonly value?: unknown }).value;

      return typeof literal === "string" ? literal : "";
    })
    .join("");

  if (text.includes("json_set")) {
    const current = jsonObject(row[fallbackKey]);
    const next = jsonObject(incoming?.[fallbackKey]);

    return {
      ...current,
      checkIns: (typeof current.checkIns === "number" ? current.checkIns : 1) + 1,
      lastSeenAt: next.lastSeenAt ?? current.lastSeenAt ?? null,
    };
  }

  let base: RowValue | undefined;
  let delta = 0;

  for (const chunk of chunks) {
    if (isColumnChunk(chunk)) base = row[columnName(chunk)];

    const text = (chunk as { readonly value?: unknown }).value;

    if (typeof text === "string") {
      const match = /^([+-])\s*(\d+)$/.exec(text.trim());

      if (match) delta += Number(match[1] === "-" ? `-${match[2]}` : match[2]);
    }
  }

  const current = base ?? row[fallbackKey];

  return typeof current === "number" ? current + delta : value;
};

class UpdateBuilder {
  private readonly store: Store;
  private readonly table: string;
  private readonly beforeWrite: BeforeWrite;
  private patch: Row = {};
  private condition: unknown;
  private returnRows = false;

  constructor(store: Store, table: string, beforeWrite: BeforeWrite) {
    this.store = store;
    this.table = table;
    this.beforeWrite = beforeWrite;
  }

  set(value: Row) {
    this.patch = value;

    return this;
  }

  where(condition: any) {
    this.condition = condition;

    return this;
  }

  returning(_fields?: Row) {
    this.returnRows = true;

    return this;
  }

  private execute() {
    const failure = this.beforeWrite("update", this.table);

    if (failure) throw failure;

    const updated: Row[] = [];

    for (const row of this.store[this.table]) {
      if (!matches(this.condition, row)) continue;

      for (const [key, value] of Object.entries(this.patch)) {
        if (value === undefined) continue;

        row[key] = resolveSqlValue(value, row, key);
      }

      updated.push(row);
    }

    return this.returnRows ? updated : { affectedRows: updated.length };
  }

  pipe(...operators: Array<(value: any) => any>) {
    let value: any = Effect.sync(() => this.execute());

    for (const operator of operators) value = operator(value);

    return value;
  }

  [Symbol.iterator]() {
    return Effect.sync(() => this.execute())[Symbol.iterator]();
  }
}

class DeleteBuilder {
  private readonly store: Store;
  private readonly table: string;
  private readonly beforeWrite: BeforeWrite;
  private condition: any;
  private limitCount?: number;
  private returnRows = false;

  constructor(store: Store, table: string, beforeWrite: BeforeWrite) {
    this.store = store;
    this.table = table;
    this.beforeWrite = beforeWrite;
  }

  where(condition: any) {
    this.condition = condition;

    return this;
  }

  limit(count: number) {
    this.limitCount = count;

    return this;
  }

  returning() {
    this.returnRows = true;

    return this;
  }

  [Symbol.iterator]() {
    // Drizzle executes deletes lazily and resolves to affectedRows unless a
    // RETURNING clause was requested. Keeping that shape lets chunk-bound
    // maintenance tests observe the same termination condition as MySQL.
    return Effect.sync(() => {
      const failure = this.beforeWrite("delete", this.table);

      if (failure) throw failure;

      const matching = (this.store[this.table] ?? []).filter((row) => matches(this.condition, row));
      const removed = this.limitCount === undefined ? matching : matching.slice(0, this.limitCount);
      const removedSet = new Set(removed);

      this.store[this.table] = (this.store[this.table] ?? []).filter((row) => !removedSet.has(row));

      return this.returnRows ? removed : { affectedRows: removed.length };
    })[Symbol.iterator]();
  }
}

export const makeDb = (
  initial: Partial<Store> = {},
  tables: Record<string, DrizzleTable> = defaultTables,
  observe?: SelectObserver,
): TestDb => {
  const store: Store = Object.fromEntries(
    Object.values(tables).map((table) => [tableName(table), []]),
  );

  for (const [key, rows] of Object.entries(initial))
    store[key] = (rows ?? []).map((row) => ({ ...row }));

  const query = Object.fromEntries(
    Object.entries(tables).map(([key, table]) => [
      key,
      {
        findFirst: ({ where }: { where?: any } = {}) =>
          Effect.sync(() => store[tableName(table)].find((row) => matches(where, row))),
        findMany: ({ where }: { where?: any } = {}) =>
          Effect.sync(() => store[tableName(table)].filter((row) => matches(where, row))),
      },
    ]),
  );

  const failures: Array<{ operation: WriteOperation; table: string; error: Error }> = [];
  const beforeWrite: BeforeWrite = (operation, table) => {
    const index = failures.findIndex(
      (rule) => rule.operation === operation && rule.table === table,
    );

    if (index === -1) return undefined;

    return failures.splice(index, 1)[0]!.error;
  };

  const db: any = {
    store,
    query,
    insert: (table: any) => new InsertBuilder(store, tableName(table), beforeWrite),
    update: (table: any) => new UpdateBuilder(store, tableName(table), beforeWrite),
    delete: (table: any) => new DeleteBuilder(store, tableName(table), beforeWrite),
    select: (fields?: any) => new SelectBuilder(store, fields, observe),
    // The fake cannot execute arbitrary SQL. A caller that wants the set-based
    // policy aggregate must opt in explicitly; otherwise it uses the resolver.
    execute: () => {
      throw new Error("raw SQL not supported by the in-memory test store");
    },
    /** Fail the next matching write so transaction rollback is observable. */
    failNextWrite: (operation: WriteOperation, table: string, error?: Error) => {
      failures.push({
        operation,
        table,
        error: error ?? new Error(`Injected ${operation} failure for ${table}`),
      });

      return db;
    },
    // The production Db wraps this work in one transaction. The fake runs it
    // eagerly but restores the previous rows if it fails, so rollback paths are
    // observable without a database.
    transaction: <A, E, R>(work: (tx: any) => Effect.Effect<A, E, R>): Effect.Effect<A, E, R> => {
      const snapshot = Object.fromEntries(
        Object.entries(store).map(([name, rows]) => [name, rows.map((row) => ({ ...row }))]),
      );

      const rollback = Effect.sync(() => {
        for (const [name, rows] of Object.entries(snapshot)) store[name] = rows;
      });

      return Effect.suspend(() => work(db)).pipe(Effect.onError(() => rollback));
    },
  };

  return db;
};

// SAFETY: tests provide every service layer before running, so no requirements
// remain at the boundary; `any` keeps the call sites free of layer plumbing.
export const runEffect = async <A, E>(
  effect: Effect.Effect<A, E, any> | Promise<Effect.Effect<A, E, any>>,
) =>
  Effect.runPromise(
    (await effect).pipe(
      Effect.provide(HttpClientTest),
      Effect.provideService(R2, makeTestR2()),
    ) as Effect.Effect<A, E, never>,
  );

/** Run a helper that reads object storage from the Effect context. */
export const runWithBucket = async <A, E>(
  effect: Effect.Effect<A, E, R2 | HttpClient.HttpClient>,
  bucket: R2Bucket,
) => runEffect(effect.pipe(Effect.provideService(R2, R2.make(bucket))));

const emptyBucket = (): R2Bucket => ({
  head: async () => null,
  get: async () => null,
  put: async (key) => ({
    key,
    version: "1",
    size: 0,
    etag: "etag",
    httpEtag: "etag",
    uploaded: new Date(),
  }),
  delete: async () => undefined,
  list: async () => ({ objects: [], truncated: false, delimitedPrefixes: [] }),
});

/** An R2 service for sweeps that require storage but do not inspect objects. */
export const makeTestR2 = (bucket: R2Bucket = emptyBucket()): R2["Service"] => R2.make(bucket);

export const request = (
  headers: Record<string, string> = {},
): HttpServerRequest.HttpServerRequest =>
  // SAFETY: handler tests only read `headers`; the service surfaces under test
  // never touch the method, URL or body stream of the request.
  ({ headers }) as HttpServerRequest.HttpServerRequest;

export const header = (response: any, name: string) =>
  response.headers?.get?.(name) ??
  response.headers?.[name.toLowerCase()] ??
  response.headers?.[name];

export const cookieFrom = (response: any) => header(response, "set-cookie")?.split(";")[0] ?? "";

const defaultStripeClient = () => ({
  customers: {
    search: async () => ({ data: [] }),
    async *list() {},
    create: async () => ({ id: "cus_created" }),
    update: async (id: string, params: { name?: string }) => ({ id, name: params.name ?? null }),
    retrieve: async (id: string) => ({ id, name: null }),
  },
  billingPortal: {
    sessions: {
      create: async ({ return_url }: { return_url: string }) => ({ url: return_url }),
    },
  },
  checkout: {
    sessions: {
      create: async ({ success_url }: { success_url: string }) => ({
        id: "cs_test_created",
        url: `https://checkout.stripe.test/${success_url}`,
      }),
    },
  },
  invoices: {
    list: async () => ({ data: [] }),
  },
  subscriptions: {
    retrieve: async (id: string) => ({ id, status: "active", items: { data: [] } }),
    update: async (id: string) => ({ id }),
    cancel: async (id: string) => ({ id }),
  },
});

/** Any Stripe method double for the members these billing paths call. */
type StripeClientDouble = (...args: Array<any>) => Promise<any>;

/** Per-test replacements merged one level into each Stripe namespace. */
type StripeClientOverrides = {
  readonly customers?: Partial<{
    search: StripeClientDouble;
    create: StripeClientDouble;
    update: StripeClientDouble;
    retrieve: StripeClientDouble;
  }>;
  readonly billingPortal?: {
    readonly sessions?: Partial<{ create: StripeClientDouble }>;
  };
  readonly checkout?: {
    readonly sessions?: Partial<{ create: StripeClientDouble }>;
  };
  readonly invoices?: Partial<{ list: StripeClientDouble }>;
  readonly subscriptions?: Partial<{
    retrieve: StripeClientDouble;
    update: StripeClientDouble;
    cancel: StripeClientDouble;
  }>;
};

/**
 * A partial Stripe SDK double covering the members the billing paths use.
 * The enterprise service accepts the real `Stripe` surface, so the double is
 * intentionally typed loosely rather than faking the whole SDK.
 */
export const makeStripeClient = (overrides: StripeClientOverrides = {}): any => {
  const client = defaultStripeClient();

  return {
    customers: { ...client.customers, ...overrides.customers },
    billingPortal: {
      sessions: { ...client.billingPortal.sessions, ...overrides.billingPortal?.sessions },
    },
    checkout: {
      sessions: { ...client.checkout.sessions, ...overrides.checkout?.sessions },
    },
    invoices: { ...client.invoices, ...overrides.invoices },
    subscriptions: { ...client.subscriptions, ...overrides.subscriptions },
  };
};

import { servicesSchema } from "@mattrax/enterprise-billing";
import type { ServicesDb } from "@mattrax/enterprise-billing";

/** A fake database whose tables are the isolated services billing schema. */
export const makeServicesDb = (initial: Partial<Store> = {}): TestDb & ServicesDb => {
  const db = makeDb(initial, servicesSchema);
  const insert = db.insert.bind(db);

  // The fake store does not enforce primary keys. The Stripe ledger relies on
  // the D1 batch aborting when two deliveries claim the same event id, so
  // reproduce exactly that constraint here.
  db.insert = ((table: any) => {
    const builder: any = insert(table);

    if (table !== servicesSchema.stripeEvent) return builder;

    const values = builder.values.bind(builder);

    builder.values = (rows: any) => {
      const row = Array.isArray(rows) ? rows[0] : rows;

      if (db.store.services_stripe_event.some((existing: any) => existing.id === row.id))
        return Effect.fail(new Error("UNIQUE constraint failed: services_stripe_event.id"));

      return values(rows);
    };

    return builder;
  }) as typeof db.insert;

  return db as TestDb & ServicesDb;
};
