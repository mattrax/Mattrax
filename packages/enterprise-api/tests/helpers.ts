import { Effect, Layer, Schema } from "effect";
import { sql } from "drizzle-orm";
import { HttpRouter, HttpServerRequest } from "effect/http";
import { HttpClient } from "effect/http";
import { R2 } from "@mattrax/enterprise-core";
import type { PlanLimitsConfig, R2Bucket } from "@mattrax/enterprise-core";
import { createEnterpriseSchema, StorageUsageCache } from "@mattrax/enterprise-backend";
import type {
  AndroidDeliveryConfig,
  EnterpriseDb,
  EnterpriseSchema,
  OnboardingEmailBranding,
  SoftwareUpdateCache,
} from "@mattrax/enterprise-backend";
import type { ApnsService } from "@mattrax/apns";
import type {
  BackgroundDeliveryService,
  WebhookAddressLookup,
  WebhookDestinationCache,
  WebhookDestinationPolicyService,
} from "@mattrax/mdm-core";
import type { AzureGraphService } from "@mattrax/azure-graph";
import type { AppleApiConfig } from "@mattrax/apple-business-manager";
import type { ApnsIdentityClient, BillingOperations } from "@mattrax/enterprise-billing";
import type { EmailTransport } from "@mattrax/email";
import type { GoogleWorkspaceCredentials } from "@mattrax/google-workspace";
import type { AppleProfileSigningConfig } from "@mattrax/dm-apple";
import type {
  ApplicationStoreService,
  EnterpriseAuth,
  EnterpriseErrorDiagnostics,
} from "@mattrax/enterprise-domain";
import type { EnterpriseAnalytics, EnterpriseRuntimeConfig } from "@mattrax/enterprise-api";

export const schema = createEnterpriseSchema();

/**
 * Deterministic DNS answer for tests that create or deliver webhooks. The
 * resolver is a seam precisely so a unit test never dials public DNS.
 */
export const publicWebhookAddressLookup: WebhookAddressLookup = () =>
  Effect.succeed([{ type: "A", value: "93.184.216.34", ttlSeconds: 60 }]);

/**
 * A sentinel bucket for tests that only construct the service. Any storage
 * access is a test bug: callers that exercise uploads, backups or deletes pass
 * their own tracking bucket to `makeTestR2`.
 */
export const makeTestR2Bucket = (): R2Bucket => {
  const unexpected = (operation: string): never => {
    throw new Error(`Unexpected R2 ${operation} in a test that did not inject a storage fake.`);
  };

  return {
    head: async () => unexpected("head"),
    get: async () => unexpected("get"),
    put: async () => unexpected("put"),
    delete: async () => unexpected("delete"),
    list: async () => unexpected("list"),
  };
};

/** A minimal working bucket for tests that exercise artifacts end to end. */
export const makeMemoryR2Bucket = (now = new Date()): R2Bucket => {
  const objects = new Map<string, string>();

  return {
    put: async (key, value) => {
      const body = String(value);
      objects.set(key, body);

      return {
        key,
        version: "1",
        size: body.length,
        etag: "etag",
        httpEtag: "etag",
        uploaded: now,
      };
    },
    get: async (key) => {
      const body = objects.get(key);

      if (body === undefined) return null;

      return {
        key,
        version: "1",
        size: body.length,
        etag: "etag",
        httpEtag: "etag",
        uploaded: now,
        body: new ReadableStream(),
        bodyUsed: false,
        text: async () => body,
        arrayBuffer: async () => new TextEncoder().encode(body).buffer,
        json: async () => JSON.parse(body),
        blob: async () => new Blob([body]),
      };
    },
    head: async () => null,
    delete: async (keys) => {
      for (const key of Schema.is(Schema.String)(keys) ? [keys] : keys) objects.delete(key);
    },
    list: async () => ({ objects: [], truncated: false, delimitedPrefixes: [] }),
  };
};

/** The Effect service a deployment layer would inject at the app boundary. */
export const makeTestR2 = (bucket: R2Bucket = makeTestR2Bucket()): R2["Service"] => R2.make(bucket);

/**
 * Flat test overrides accepted by `createEnterpriseService` before options were
 * grouped. The helper maps them once into the same `EnterpriseRuntimeConfig`
 * production assembles, so tests exercise the single assembly path.
 */
export type FlatEnterpriseTestConfig = {
  readonly db: EnterpriseDb;
  readonly schema: EnterpriseSchema;
  /** Opt into the real-MySQL set-based policy queries. */
  readonly supportsSetBasedPolicySummary?: boolean;
  readonly origin: string;
  readonly r2: R2["Service"];
  readonly usageCache?: StorageUsageCache;
  readonly auth: EnterpriseAuth["Service"];
  readonly authSecret?: string;
  readonly billing?: BillingOperations;
  readonly planLimits?: PlanLimitsConfig;
  readonly apns?: ApnsService.Service;
  /** Host-owned delivery queue; omitted keeps the inline path. */
  readonly backgroundDelivery?: BackgroundDeliveryService;
  readonly android?: AndroidDeliveryConfig;
  readonly appleApi?: AppleApiConfig;
  readonly applicationStore?: ApplicationStoreService["Service"];
  readonly appleProfileSigning?: AppleProfileSigningConfig;
  readonly enrollmentProfileTtlSeconds?: number;
  readonly cloudAppleVendorCert?: string;
  readonly cloudAppleVendorKey?: string;
  readonly apnsIdentity?: ApnsIdentityClient;
  readonly windowsFederated?: {
    readonly audience?: string;
    readonly authServiceUrl?: (tenantId: string) => string;
  };
  readonly windowsFailureRetentionDays?: number;
  readonly windowsDiagnosticsMaxBytes?: number;
  readonly softwareUpdateFeedUrl?: string;
  readonly softwareUpdateCacheTtlMs?: number;
  readonly softwareUpdateRetryMs?: number;
  readonly softwareUpdateTimeoutMs?: number;
  readonly softwareUpdateSupportedMajors?: number;
  readonly softwareUpdateDisabled?: boolean;
  readonly softwareUpdateHttpClient?: HttpClient.HttpClient;
  readonly softwareUpdateCache?: SoftwareUpdateCache["Service"];
  readonly email?: EmailTransport;
  readonly invitationFromEmail?: string;
  readonly branding?: OnboardingEmailBranding | null;
  readonly analytics?: EnterpriseAnalytics;
  readonly azureGraph?: AzureGraphService;
  readonly azureClientId?: string;
  readonly googleWorkspace?: GoogleWorkspaceCredentials;
  readonly entraConsentRevocationTimeoutMs?: number;
  readonly errorDiagnostics?: EnterpriseErrorDiagnostics["Service"];
  readonly webhookTimeoutMs?: number;
  /** Deterministic DNS answers for webhook destination checks. */
  readonly webhookAddressLookup?: WebhookAddressLookup;
  readonly webhookDestinationCache?: WebhookDestinationCache;
  readonly webhookDestination?: WebhookDestinationPolicyService;
};

export const makeTestEnterpriseConfig = (
  input: FlatEnterpriseTestConfig,
): EnterpriseRuntimeConfig => ({
  deployment: { mode: "test", origin: input.origin },
  database: {
    db: input.db,
    schema: input.schema,
    supportsSetBasedPolicySummary: input.supportsSetBasedPolicySummary,
  },
  auth: {
    mode: "test",
    service: input.auth,
    secret: input.authSecret,
  },
  storage: { r2: input.r2, usageCache: input.usageCache },
  billing: { operations: input.billing, planLimits: input.planLimits },
  apple: {
    apns: input.apns,
    backgroundDelivery: input.backgroundDelivery,
    android: input.android,
    appleApi: input.appleApi,
    profileSigning: input.appleProfileSigning,
    enrollmentProfileTtlSeconds: input.enrollmentProfileTtlSeconds,
    cloudAppleVendorCert: input.cloudAppleVendorCert,
    cloudAppleVendorKey: input.cloudAppleVendorKey,
    apnsIdentity: input.apnsIdentity,
  },
  windows: {
    federated: input.windowsFederated,
    failureRetentionDays: input.windowsFailureRetentionDays,
    diagnosticsMaxBytes: input.windowsDiagnosticsMaxBytes,
  },
  softwareUpdates: {
    feedUrl: input.softwareUpdateFeedUrl,
    cacheTtlMs: input.softwareUpdateCacheTtlMs,
    retryMs: input.softwareUpdateRetryMs,
    timeoutMs: input.softwareUpdateTimeoutMs,
    supportedMajors: input.softwareUpdateSupportedMajors,
    disabled: input.softwareUpdateDisabled,
    httpClient: input.softwareUpdateHttpClient,
    cache: input.softwareUpdateCache,
  },
  email: {
    transport: input.email,
    invitationFromEmail: input.invitationFromEmail,
    branding: input.branding,
  },
  analytics: { sink: input.analytics },
  directory: {
    azureGraph: input.azureGraph,
    azureClientId: input.azureClientId,
    googleWorkspace: input.googleWorkspace,
    entraConsentRevocationTimeoutMs: input.entraConsentRevocationTimeoutMs,
  },
  applications: { applicationStore: input.applicationStore },
  operations: {
    errorDiagnostics: input.errorDiagnostics,
    webhookTimeoutMs: input.webhookTimeoutMs,
    webhookAddressLookup: input.webhookAddressLookup,
    webhookDestinationCache: input.webhookDestinationCache,
    webhookDestination: input.webhookDestination,
  },
});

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

export type TestDb = EnterpriseDb & {
  readonly store: Record<string, any[]>;
  readonly query: any;
  /** Every write builder the service executed, from the pool or a transaction. */
  readonly writes: Array<{ readonly operation: WriteOperation; readonly table: string }>;
  /** Every select the service executed, with the predicate and columns it asked for. */
  readonly reads: Array<{
    readonly table: string;
    readonly sql: string;
    readonly projection: string;
    readonly params: ReadonlyArray<unknown>;
  }>;
  /** Pool writes attempted while a transaction was open (a test failure). */
  readonly transactionViolations: Error[];
  failNextWrite(
    operation: WriteOperation,
    table: string,
    options?: { readonly occurrence?: number; readonly error?: unknown },
  ): TestDb;
};

const tableSymbol = (description: string) => (value: Row) =>
  Object.getOwnPropertySymbols(value).find((symbol) => symbol.description === description)!;

const nameSymbol = tableSymbol("drizzle:Name");

const tableName = (table: any): string => table?.[nameSymbol(table)];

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

      if (op.toLowerCase().includes(" is null"))
        predicates.push((row) => (key in row ? row[key] : row[fallback]) == null);

      if (op.includes(" > ") && "value" in param)
        predicates.push(
          (row) => comparable(key in row ? row[key] : row[fallback]) > comparable(param.value),
        );

      if (op.includes(" < ") && "value" in param)
        predicates.push(
          (row) => comparable(key in row ? row[key] : row[fallback]) < comparable(param.value),
        );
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

/**
 * MySQL considers a row changed only when at least one assigned value differs.
 * Dates compare by instant and JSON-shaped values compare structurally so a
 * same-scope re-consent is modelled as `affectedRows: 0`.
 */
const sameValue = (left: RowValue | undefined, right: RowValue): boolean => {
  // MySQL has one NULL value: assigning undefined/null over NULL is unchanged.
  const a = left === undefined ? null : left;
  const b = right === undefined ? null : right;

  if (a instanceof Date && b instanceof Date) return a.getTime() === b.getTime();

  if (Array.isArray(a) && Array.isArray(b))
    return a.length === b.length && a.every((item, index) => sameValue(item, b[index]!));

  if (a !== null && b !== null && typeof a === "object" && typeof b === "object")
    return JSON.stringify(a) === JSON.stringify(b);

  return a === b;
};

/**
 * Evaluate a bulk `CASE <column> WHEN $n THEN $m ... ELSE <column> END`
 * assignment against one row. The dashboard layout endpoint writes every
 * changed widget in one statement; the fake needs the same per-row result a
 * database would produce. Unknown SQL assignments keep their previous
 * behaviour (stored as-is) so no other test changes shape.
 */
const caseAssignment = (
  assignment: any,
  row: Row,
): { readonly found: false } | { readonly found: true; readonly value: RowValue | undefined } => {
  const query = queryFor(assignment);

  if (!query) return { found: false };

  const text = query.sql.trim();
  const shape =
    /^case\s+"([^"]+)"\."([^"]+)"\s+([\s\S]+)\s+else\s+"([^"]+)"\."([^"]+)"\s+end$/i.exec(text);

  if (!shape) {
    // A CASE the fake cannot evaluate must fail loudly: silently storing the
    // SQL object would make a new bulk write look correct while never applying
    // its per-row values.
    if (/^case\b/i.test(text))
      throw new Error(`Unsupported CASE assignment in the test database fake: ${text}`);

    return { found: false };
  }

  const subject = rowValue(row, shape[1], shape[2]);

  for (const branch of shape[3]!.matchAll(/when\s+\$(\d+)\s+then\s+\$(\d+)/gi)) {
    const expected = query.params[Number(branch[1]) - 1] as RowValue;

    if (sameValue(subject, expected))
      return { found: true, value: query.params[Number(branch[2]) - 1] as RowValue };
  }

  return { found: true, value: rowValue(row, shape[4]!, shape[5]!) };
};

/** Resolve a simple arithmetic assignment (`"table"."column" - $1`). */
const arithmeticAssignment = (
  assignment: any,
  row: Row,
): { readonly found: false } | { readonly found: true; readonly value: number } => {
  const query = queryFor(assignment);

  if (!query) return { found: false };

  const match = query.sql
    .trim()
    .match(/^"([^"]+)"\."([^"]+)"\s*([+-])\s*\$(\d+)$/);

  if (!match) return { found: false };

  const current = Number(rowValue(row, match[1], match[2]));
  const operand = Number(query.params[Number(match[4]) - 1]);

  if (!Number.isFinite(current) || !Number.isFinite(operand)) return { found: false };

  return {
    found: true,
    value: match[3] === "-" ? current - operand : current + operand,
  };
};

/** Resolve one SET assignment for a row, interpreting the supported bulk CASE. */
const resolveAssignment = (assignment: any, row: Row): RowValue => {
  const conditional = caseAssignment(assignment, row);

  if (conditional.found) return conditional.value ?? null;

  const arithmetic = arithmeticAssignment(assignment, row);

  return arithmetic.found ? arithmetic.value : assignment;
};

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

const MONTHS_SHORT = [
  "Jan",
  "Feb",
  "Mar",
  "Apr",
  "May",
  "Jun",
  "Jul",
  "Aug",
  "Sep",
  "Oct",
  "Nov",
  "Dec",
] as const;

const MONTHS_LONG = [
  "January",
  "February",
  "March",
  "April",
  "May",
  "June",
  "July",
  "August",
  "September",
  "October",
  "November",
  "December",
] as const;

/**
 * Render a UTC date the way MySQL's `date_format` does for the tokens the
 * device search uses. The fake runs without a database, so SQL that formats a
 * column (rather than comparing it) needs a local implementation.
 */
const mysqlDateFormat = (date: Date, format: string) => {
  const pad = (value: number) => String(value).padStart(2, "0");

  const replacements = new Map<string, string>([
    ["%Y", String(date.getUTCFullYear())],
    ["%y", String(date.getUTCFullYear()).slice(-2)],
    ["%m", pad(date.getUTCMonth() + 1)],
    ["%c", String(date.getUTCMonth() + 1)],
    ["%d", pad(date.getUTCDate())],
    ["%e", String(date.getUTCDate())],
    ["%H", pad(date.getUTCHours())],
    ["%i", pad(date.getUTCMinutes())],
    ["%s", pad(date.getUTCSeconds())],
    ["%b", MONTHS_SHORT[date.getUTCMonth()]],
    ["%M", MONTHS_LONG[date.getUTCMonth()]],
  ]);

  return format.replaceAll(/%[YymcdeHisbM]/g, (token) => replacements.get(token) ?? token);
};

const rowValue = (row: Row, table: string | undefined, column: string) => {
  const name = camel(column);
  const key = table ? `${table}.${name}` : name;

  return key in row ? row[key] : (row[column] ?? row[name]);
};

const matchesLeaf = (sql: string, params: any[], row: Row): boolean => {
  const isNull = sql.match(/^(?:"([^"]+)"\.)?"([^"]+)"\s+is\s+null$/i);

  if (isNull) return rowValue(row, isNull[1], isNull[2]) == null;

  const isNotNull = sql.match(/^(?:"([^"]+)"\.)?"([^"]+)"\s+is\s+not\s+null$/i);

  if (isNotNull) return rowValue(row, isNotNull[1], isNotNull[2]) != null;

  // `date_format("device"."last_seen_at", '%Y-%m-%d') like $1`.
  const dateFormatLike = sql.match(
    /^date_format\("([^"]+)"\."([^"]+)",\s*'([^']*)'\)\s+like\s+\$(\d+)$/i,
  );

  if (dateFormatLike) {
    const value = rowValue(row, dateFormatLike[1], dateFormatLike[2]);

    if (value == null) return false;

    const date =
      value instanceof Date ? value : Schema.is(Schema.String)(value) ? new Date(value) : null;

    if (!date || Number.isNaN(date.getTime())) return false;

    return likeRegex(String(params[Number(dateFormatLike[4]) - 1])).test(
      mysqlDateFormat(date, dateFormatLike[3]),
    );
  }

  // `lower("device_application"."name") like $1`.
  const lowerLike = sql.match(/^lower\("([^"]+)"\."([^"]+)"\)\s+like\s+\$(\d+)$/i);

  if (lowerLike) {
    const actual = rowValue(row, lowerLike[1], lowerLike[2]);

    return (
      actual != null &&
      likeRegex(String(params[Number(lowerLike[3]) - 1])).test(String(actual).toLowerCase())
    );
  }

  // A subquery bound as a single parameter (`in $1`, `not in $1`). The caller
  // resolves the parameter to the ids the subquery selects.
  const inParam = sql.match(/^(?:"([^"]+)"\.)?"([^"]+)"\s+(not\s+)?in\s+\$(\d+)$/i);

  if (inParam) {
    const list = params[Number(inParam[4]) - 1];
    const values = Array.isArray(list) ? list.map((entry) => comparable(entry)) : [];
    const found = values.includes(comparable(rowValue(row, inParam[1], inParam[2])));

    return inParam[3] ? !found : found;
  }

  const inList = sql.match(/^(?:"([^"]+)"\.)?"([^"]+)"\s+in\s+\(([^)]*)\)$/i);

  if (inList) {
    const values = [...inList[3].matchAll(/\$(\d+)/g)].map((match) => params[Number(match[1]) - 1]);

    return values.includes(rowValue(row, inList[1], inList[2]));
  }

  // Column-to-column comparison, which is how drizzle renders a join's ON
  // clause (`"organization"."id" = "member"."organization_id"`).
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

/**
 * Params that hold a select builder (an `inArray`/`notInArray` subquery) are
 * evaluated to the ids it selects so the outer SQL can stay a string match.
 */
type SelectExecutor = { execute(): Row[] };

const isSelectExecutor = (value: unknown): value is SelectExecutor =>
  value instanceof SelectBuilder;

const resolveParams = (params: any[]) =>
  params.map((param) =>
    isSelectExecutor(param) ? param.execute().map((selected) => Object.values(selected)[0]) : param,
  );

const matchesQuery = (condition: any, row: Row) => {
  const query = queryFor(condition);

  if (!query) return true;

  return matchesSql(query.sql, resolveParams(query.params), row);
};

/**
 * The two filter shapes the fake understands. `Schema.Any` keeps arbitrary
 * column values (dates included) comparable, matching the production operators.
 */
const FieldFilter = Schema.Struct({
  isNull: Schema.optional(Schema.Any),
  eq: Schema.optional(Schema.Any),
  like: Schema.optional(Schema.String),
});

const matchesFieldFilter = (filter: RowValue, value: RowValue): boolean => {
  if (Schema.is(FieldFilter)(filter)) {
    if ("isNull" in filter) return value == null;

    if ("eq" in filter) return value === filter.eq;

    if ("like" in filter) return value != null && likeRegex(filter.like!).test(String(value));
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

/**
 * Evaluate the small aggregate surface the fake DB supports. `queryFor` renders
 * a drizzle `count()`/`max()`/`countDistinct()` expression to the same SQL the
 * production builder sends, and the column reference tells the fake what to
 * aggregate.
 */
const aggregateValue = (field: any, rows: Row[]): RowValue | undefined => {
  const query = queryFor(field);
  const sql = query?.sql?.trim();

  if (!sql) return undefined;

  if (/^count\(\*\)$/i.test(sql)) return rows.length;

  const distinct = /^count\(distinct\s+"([^"]+)"\."([^"]+)"\)$/i.exec(sql);

  if (distinct)
    return new Set(rows.map((row) => comparable(rowValue(row, distinct[1], distinct[2])))).size;

  // `max(coalesce(name, bundle_id))` is the inventory sort key, so unnamed
  // bundles sort by their id rather than first.
  const coalesced = /^max\(coalesce\("([^"]+)"\."([^"]+)",\s*"([^"]+)"\."([^"]+)"\)\)$/i.exec(sql);

  if (coalesced) {
    let best: Comparable | undefined;
    let bestValue: RowValue = null;

    for (const row of rows) {
      const value =
        rowValue(row, coalesced[1], coalesced[2]) ?? rowValue(row, coalesced[3], coalesced[4]);
      const normalized = comparable(value);

      if (best === undefined || compareComparable(normalized, best) > 0) {
        best = normalized;
        bestValue = value;
      }
    }

    return bestValue;
  }

  const minMax = /^(max|min|sum)\("([^"]+)"\."([^"]+)"\)$/i.exec(sql);

  if (!minMax) return undefined;

  if (minMax[1]!.toLowerCase() === "sum")
    return rows.reduce(
      (total, row) => total + Number(rowValue(row, minMax[2], minMax[3]) ?? 0),
      0,
    );

  const descending = minMax[1].toLowerCase() === "max";
  let best: Comparable | undefined;
  let bestValue: RowValue = undefined;

  for (const row of rows) {
    const value = rowValue(row, minMax[2], minMax[3]);
    const normalized = comparable(value);

    if (
      best === undefined ||
      (descending
        ? compareComparable(normalized, best) > 0
        : compareComparable(normalized, best) < 0)
    ) {
      best = normalized;
      bestValue = value;
    }
  }

  return bestValue;
};

const normalizedSql = (value: string) => value.replaceAll(/\s+/g, " ").trim().toLowerCase();

/** Evaluate a grouped query's `HAVING` against the aggregates it selects. */
const groupedConditionMatches = (
  condition: any,
  fields: any,
  rows: ReadonlyArray<Row>,
): boolean => {
  const query = queryFor(condition);

  if (!query) return true;

  const aggregates = new Map<string, RowValue>();

  for (const field of Object.values(fields ?? {})) {
    const text = queryFor(field)?.sql?.trim();

    if (!text) continue;

    const value = aggregateValue(field, [...rows]);

    aggregates.set(normalizedSql(text), value === undefined ? null : value);
  }

  return groupedConditionText(query.sql, query.params, aggregates, rows);
};

/**
 * Evaluate an aggregate written in a `HAVING` clause. The total query selects
 * only the group key, so the aggregate it filters on is not in `fields` and
 * must be parsed out of the condition.
 */
const aggregateValueFromText = (expression: string, rows: ReadonlyArray<Row>): RowValue => {
  const text = normalizedSql(expression);
  const distinct = /^count\(distinct\s+"([^"]+)"\."([^"]+)"\)$/.exec(text);

  if (distinct)
    return new Set(rows.map((row) => comparable(rowValue(row, distinct[1], distinct[2])))).size;

  if (/^count\(/.test(text)) return rows.length;

  const minMax = /^(max|min|sum)\("([^"]+)"\."([^"]+)"\)$/.exec(text);

  if (!minMax) return undefined;

  if (minMax[1].toLowerCase() === "sum")
    return rows.reduce(
      (total, row) => total + Number(rowValue(row, minMax[2], minMax[3]) ?? 0),
      0,
    );

  const descending = minMax[1].toLowerCase() === "max";
  let best: Comparable | undefined;
  let bestValue: RowValue = null;

  for (const row of rows) {
    const value = rowValue(row, minMax[2], minMax[3]);
    const normalized = comparable(value);

    if (
      best === undefined ||
      (descending
        ? compareComparable(normalized, best) > 0
        : compareComparable(normalized, best) < 0)
    ) {
      best = normalized;
      bestValue = value;
    }
  }

  return bestValue;
};

const groupedConditionText = (
  text: string,
  params: ReadonlyArray<unknown>,
  aggregates: ReadonlyMap<string, RowValue>,
  rows: ReadonlyArray<Row>,
): boolean => {
  const value = stripOuterParens(text);
  const orParts = splitTopLevel(value, " or ");

  if (orParts.length > 1)
    return orParts.some((part) => groupedConditionText(part, params, aggregates, rows));

  const andParts = splitTopLevel(value, " and ");

  if (andParts.length > 1)
    return andParts.every((part) => groupedConditionText(part, params, aggregates, rows));

  const comparison = value.match(/^(.*?)\s*(<=|>=|<>|!=|<|>|=)\s*\$(\d+)$/);

  if (!comparison) throw new Error(`Unsupported grouped HAVING expression: ${value}`);

  const expression = normalizedSql(comparison[1]!);
  let actual: RowValue | undefined;

  if (aggregates.has(expression)) actual = aggregates.get(expression);
  else {
    actual = aggregateValueFromText(expression, rows);

    if (actual === undefined)
      throw new Error(`Unsupported grouped HAVING aggregate: ${expression}`);
  }

  const expected = params[Number(comparison[3]) - 1];
  const operator = comparison[2]!;

  if (operator === "=" || operator === "<>" || operator === "!=") {
    const equal =
      actual === expected ||
      ((typeof actual === "boolean" || typeof expected === "boolean") &&
        Number(actual) === Number(expected)) ||
      compareComparable(comparable(actual), comparable(expected as RowValue)) === 0;

    return operator === "=" ? equal : !equal;
  }

  const order = compareComparable(comparable(actual), comparable(expected as RowValue));

  if (operator === "<") return order < 0;

  if (operator === "<=") return order <= 0;

  if (operator === ">") return order > 0;

  return order >= 0;
};

const columnValue = (field: any, row: Row): RowValue => {
  const prefixed = `${columnTable(field)}.${columnName(field)}`;
  const column = columnName(field);
  const camelPrefixed = `${columnTable(field)}.${camel(column)}`;

  const candidates = [prefixed, camelPrefixed, column, camel(column)];
  const match = candidates.find((candidate) => candidate in row);

  return match === undefined ? undefined : row[match];
};

const project = (fields: any, row: Row) => {
  if (!fields) return unprefix(row);

  return Object.fromEntries(
    Object.keys(fields).map((key) => {
      const field = fields[key];

      // A whole table selected as a named field (`{ member: schema.member }`)
      // is projected as an unprefixed row so callers get a nested object.
      const nested = tableName(field);

      if (nested) {
        const prefix = `${nested}.`;

        const entries = Object.entries(row)
          .filter(([name]) => name.startsWith(prefix))
          .map(([name, value]) => [name.slice(prefix.length), value]);

        // A left join with no match contributes no columns, which Drizzle
        // surfaces as `undefined` rather than an empty object.
        return [key, entries.length === 0 ? undefined : Object.fromEntries(entries)];
      }

      if (field?.table) return [key, columnValue(field, row)];

      // A nested selection of columns (`{ customRole: { id, name } }`) is an
      // object whose values are all column chunks, not a table.
      if (Schema.is(Schema.Record(Schema.String, Schema.Any))(field)) {
        const entries = Object.entries(field);

        if (entries.length > 0 && entries.every(([, value]: [string, any]) => value?.table))
          return [
            key,
            Object.fromEntries(
              entries.map(([nestedKey, value]: [string, any]) => [
                nestedKey,
                columnValue(value, row),
              ]),
            ),
          ];
      }

      if (key === "value") return [key, row.value ?? 0];

      return [key, row[key]];
    }),
  );
};

type WriteOperation = "insert" | "update" | "delete";

type WriteFailureRule = {
  readonly operation: WriteOperation;
  readonly table: string;
  remaining: number;
  readonly error: unknown;
};

type BeforeWrite = (
  operation: WriteOperation,
  table: string,
) => { readonly error: unknown } | undefined;

const prefix = (table: string, row: Row) =>
  Object.fromEntries(Object.entries(row).map(([key, value]) => [`${table}.${key}`, value]));

const unprefix = (row: Row) =>
  Object.fromEntries(
    Object.entries(row).map(([key, value]) => [
      key.includes(".") ? key.split(".").at(-1)! : key,
      value,
    ]),
  );

class SelectBuilder {
  private readonly store: Store;
  private readonly fields?: any;
  private readonly record?: (read: {
    table: string;
    sql: string;
    projection: string;
    params: ReadonlyArray<unknown>;
  }) => void;
  private table = "";
  private joins: Array<{ table: string; on?: any; kind: "inner" | "left" }> = [];
  private condition: any;
  private limitCount?: number;
  private offsetCount?: number;
  private order: Array<{ table: string; name: string; descending: boolean }> = [];
  private group: Array<{ table: string; name: string }> = [];
  private havingCondition: any;
  private subquery?: SelectBuilder;
  private setOperators: Array<{ builder: SelectBuilder; all: boolean }> = [];

  constructor(
    store: Store,
    fields?: any,
    record?: (read: {
      table: string;
      sql: string;
      projection: string;
      params: ReadonlyArray<unknown>;
    }) => void,
  ) {
    this.store = store;
    this.fields = fields;
    this.record = record;
  }

  from(table: any) {
    if (table?.__subquery) {
      this.subquery = table.__subquery;

      return this;
    }

    this.table = tableName(table);

    return this;
  }

  /** Used as `select(...).from(select(...).groupBy(...).as("alias"))`. */
  as(alias: string) {
    // Expose the projected fields like a Drizzle subquery does, so outer
    // selects and conditions can name them (`ranked.rn`). Identifiers render
    // as `"alias"."field"`, which the condition matcher understands.
    return {
      __subquery: this,
      alias,
      ...Object.fromEntries(
        Object.keys(this.fields ?? {}).map((key) => [
          key,
          sql`${sql.identifier(alias)}.${sql.identifier(key)}`,
        ]),
      ),
    };
  }

  innerJoin(table: any, on?: any) {
    this.joins.push({ table: tableName(table), on, kind: "inner" });

    return this;
  }

  /** `UNION` between two selects; the fake deduplicates the projected rows. */
  union(builder: SelectBuilder) {
    this.setOperators.push({ builder, all: false });

    return this;
  }

  /** `UNION ALL` keeps duplicate projected rows, unlike {@link union}. */
  unionAll(builder: SelectBuilder) {
    this.setOperators.push({ builder, all: true });

    return this;
  }

  leftJoin(table: any, on?: any) {
    this.joins.push({ table: tableName(table), on, kind: "left" });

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

  having(condition: any) {
    this.havingCondition = condition;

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

  /**
   * Compute `ROW_NUMBER() OVER (PARTITION BY … ORDER BY … DESC)` fields over
   * the filtered source rows. Only this window shape is used by the inventory
   * representative query.
   */
  private windowRanks(rows: ReadonlyArray<Row>) {
    const result = new Map<string, Map<Row, number>>();

    for (const [key, field] of Object.entries(this.fields ?? {})) {
      const text = normalizedSql(queryFor(field)?.sql ?? "");
      const match =
        /^row_number\(\) over \(partition by "([^"]+)"\."([^"]+)" order by "([^"]+)"\."([^"]+)" desc\)$/.exec(
          text,
        );

      if (!match) continue;

      const groups = new Map<string, Row[]>();

      for (const row of rows) {
        const groupKey = String(rowValue(row, match[1], match[2]));
        const group = groups.get(groupKey) ?? [];

        group.push(row);
        groups.set(groupKey, group);
      }

      const ranks = new Map<Row, number>();

      for (const group of groups.values()) {
        const sorted = [...group].sort((left, right) =>
          compareComparable(
            comparable(rowValue(right, match[3], match[4])),
            comparable(rowValue(left, match[3], match[4])),
          ),
        );

        sorted.forEach((row, index) => ranks.set(row, index + 1));
      }

      result.set(key, ranks);
    }

    return result;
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
    // Record the compiled predicate and projection, not the in-memory scan.
    // The fake always walks its arrays, so SQL shape is the only honest proxy
    // for the work a real database would do.
    const compiledCondition = queryFor(this.condition);

    this.record?.({
      table: this.table,
      sql: compiledCondition?.sql ?? "",
      params: compiledCondition?.params ?? [],
      projection: this.fields
        ? Object.values(this.fields)
            .map((field: any) => {
              const compiled = queryFor(field)?.sql;

              if (compiled) return compiled;

              return isColumnChunk(field) ? `"${columnTable(field)}"."${columnName(field)}"` : "";
            })
            .filter(Boolean)
            .join(", ")
        : "*",
    });

    const source = this.subquery ? this.subquery.execute() : (this.store[this.table] ?? []);
    let rows: Row[];

    if (
      this.group.length === 0 &&
      this.fields &&
      "value" in this.fields &&
      Object.keys(this.fields).length === 1
    ) {
      rows = [
        {
          value: source.filter((row) => matches(this.condition, row)).length,
        },
      ];
    } else if (this.joins.length > 0) {
      rows = this.joinRows().filter((row) => matches(this.condition, row));
    } else {
      rows = source.filter((row) => matches(this.condition, row));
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

      rows = [...buckets.values()].flatMap((bucket) =>
        !this.havingCondition || groupedConditionMatches(this.havingCondition, this.fields, bucket)
          ? [this.projectGrouped(bucket)]
          : [],
      );
    } else if (!(this.fields && "value" in this.fields && Object.keys(this.fields).length === 1)) {
      const windowRanks = this.windowRanks(rows);

      rows = rows.map((row) => {
        const projected = project(this.fields, row);

        for (const [key, ranks] of windowRanks) projected[key] = ranks.get(row);

        return projected;
      });
    }

    if (this.setOperators.length > 0) {
      const combined = [...rows];

      for (const operator of this.setOperators) combined.push(...operator.builder.execute());

      // SQL UNION deduplicates the projected rows; UNION ALL keeps them. Only
      // prefix search uses this, where every branch selects just `id`.
      if (this.setOperators.some((operator) => !operator.all)) {
        const seen = new Set<string>();

        rows = combined.filter((row) => {
          const key = JSON.stringify(row);

          if (seen.has(key)) return false;

          seen.add(key);

          return true;
        });
      } else rows = combined;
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

    return this.limitCount === undefined ? sliced : sliced.slice(0, this.limitCount);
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

  /** Nested-loop join over the joined tables, honouring inner/left semantics. */
  private joinRows() {
    let rows: Row[] = (this.store[this.table] ?? []).map((row) => prefix(this.table, row));

    for (const join of this.joins) {
      const right = this.store[join.table] ?? [];
      const next: Row[] = [];

      for (const left of rows) {
        let matched = false;

        for (const row of right) {
          const combined = { ...left, ...prefix(join.table, row) };

          if (!join.on || matches(join.on, combined)) {
            next.push(combined);
            matched = true;
          }
        }

        if (!matched && join.kind === "left") next.push(left);
      }

      rows = next;
    }

    return rows;
  }
}

class InsertBuilder {
  private readonly store: Store;
  private readonly table: string;
  private readonly beforeWrite: BeforeWrite;
  private rows: Row[] = [];
  private ignoreDuplicates = false;

  constructor(store: Store, table: string, beforeWrite: BeforeWrite) {
    this.store = store;
    this.table = table;
    this.beforeWrite = beforeWrite;
  }

  values(value: Row | Row[]) {
    this.rows = Array.isArray(value) ? value : [value];

    return this;
  }

  ignore() {
    this.ignoreDuplicates = true;

    return this;
  }

  onConflictDoNothing() {
    return this;
  }

  onDuplicateKeyUpdate() {
    return this;
  }

  onConflictDoUpdate() {
    return this;
  }

  [Symbol.iterator]() {
    return Effect.suspend(() => {
      const failure = this.beforeWrite("insert", this.table);

      if (failure) return Effect.fail(failure.error);

      const rows =
        this.ignoreDuplicates && this.table === "apple_watch_profile_use"
          ? this.rows.filter(
              (row) =>
                !this.store[this.table].some(
                  (existing) =>
                    existing.deviceId === row.deviceId &&
                    existing.tokenHash === row.tokenHash,
                ),
            )
          : this.rows;

      this.store[this.table].push(...rows.map((row) => ({ ...row })));

      // SAFETY: production MySQL returns affectedRows on the insert result;
      // this fake returns the inserted rows with the same field attached.
      const result: Array<Row> & { affectedRows?: number } = rows.map((row) => ({ ...row }));
      result.affectedRows = rows.length;

      return Effect.succeed(result);
    })[Symbol.iterator]();
  }
}

class UpdateBuilder {
  private readonly store: Store;
  private readonly table: string;
  private readonly beforeWrite: BeforeWrite;
  private patch: Row = {};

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
    return Effect.suspend(() => {
      const failure = this.beforeWrite("update", this.table);

      if (failure) return Effect.fail(failure.error);

      let affectedRows = 0;

      for (const row of this.store[this.table]) {
        if (matches(condition, row)) {
          let changed = false;

          for (const [key, value] of Object.entries(this.patch)) {
            if (value === undefined) continue;

            const assigned = resolveAssignment(value, row);

            if (!sameValue(row[key], assigned)) changed = true;

            // Store the assigned value even for a NULL no-op so fake rows
            // match the column state a real MySQL row would have.
            row[key] = assigned;
          }

          // MySQL reports changed rows, not matched rows, unless the driver
          // enables CLIENT_FOUND_ROWS. Same-value updates therefore resolve
          // with affectedRows: 0 and must not be mistaken for a lost row.
          if (changed) affectedRows++;
        }
      }

      return Effect.succeed({ affectedRows });
    });
  }
}

class DeleteBuilder {
  private readonly store: Store;
  private readonly table: string;
  private readonly beforeWrite: BeforeWrite;
  private condition: any;
  private removed: Row[] = [];

  constructor(store: Store, table: string, beforeWrite: BeforeWrite) {
    this.store = store;
    this.table = table;
    this.beforeWrite = beforeWrite;
  }

  where(condition: any) {
    this.condition = condition;
    this.removed = [];

    return this;
  }

  returning() {
    return this;
  }

  [Symbol.iterator]() {
    return Effect.suspend(() => {
      const failure = this.beforeWrite("delete", this.table);

      if (failure) return Effect.fail(failure.error);

      const kept: Row[] = [];

      for (const row of this.store[this.table]) {
        if (matches(this.condition, row)) this.removed.push(row);
        else kept.push(row);
      }

      this.store[this.table] = kept;

      return Effect.succeed(this.removed);
    })[Symbol.iterator]();
  }
}

export const makeDb = (initial: Partial<Store> = {}): TestDb => {
  const store: Store = Object.fromEntries(
    Object.values(schema).map((table) => [tableName(table), []]),
  );

  for (const [key, rows] of Object.entries(initial))
    store[key] = (rows ?? []).map((row) => ({ ...row }));

  const query = Object.fromEntries(
    Object.entries(schema).map(([key, table]) => [
      key,
      {
        findFirst: ({ where }: { where?: any } = {}) =>
          Effect.sync(() => store[tableName(table)].find((row) => matches(where, row))),
        findMany: ({ where }: { where?: any } = {}) =>
          Effect.sync(() => store[tableName(table)].filter((row) => matches(where, row))),
      },
    ]),
  );

  const failures: Array<WriteFailureRule> = [];
  const writes: Array<{ readonly operation: WriteOperation; readonly table: string }> = [];
  const reads: Array<{
    readonly table: string;
    readonly sql: string;
    readonly projection: string;
    readonly params: ReadonlyArray<unknown>;
  }> = [];
  const recordRead = (read: {
    table: string;
    sql: string;
    projection: string;
    params: ReadonlyArray<unknown>;
  }) => {
    reads.push(read);
  };
  const beforeWrite: BeforeWrite = (operation, table) => {
    writes.push({ operation, table });

    const index = failures.findIndex(
      (rule) => rule.operation === operation && rule.table === table,
    );

    if (index === -1) return undefined;

    const rule = failures[index];
    rule.remaining -= 1;

    if (rule.remaining > 0) return undefined;

    failures.splice(index, 1);

    return { error: rule.error };
  };

  // The production transaction executor is a distinct connection handle. Pass
  // a separate object here too, and record any read or write that uses the
  // pool while a transaction is open: a helper bypassing the supplied `tx`
  // would still roll back (the store is shared) but must not escape the suite
  // unnoticed. Reads matter too: holding a transaction connection while a
  // pooled read waits is how a bulk fan-out deadlocks a small pool.
  const violations: Array<Error> = [];
  let transactionDepth = 0;

  const writers = {
    insert: (table: any) => new InsertBuilder(store, tableName(table), beforeWrite),
    update: (table: any) => new UpdateBuilder(store, tableName(table), beforeWrite),
    delete: (table: any) => new DeleteBuilder(store, tableName(table), beforeWrite),
    select: (fields?: any) => new SelectBuilder(store, fields, recordRead),
  };

  const runTransaction = <A, E, R>(
    work: (tx: any) => Effect.Effect<A, E, R>,
  ): Effect.Effect<A, E, R> => {
    const snapshot = Object.fromEntries(
      Object.entries(store).map(([name, rows]) => [name, rows.map((row) => ({ ...row }))]),
    );

    const rollback = Effect.sync(() => {
      for (const [name, rows] of Object.entries(snapshot)) store[name] = rows;
    });

    return Effect.suspend(() => {
      transactionDepth++;
      return work(tx);
    }).pipe(
      Effect.onError(() => rollback),
      Effect.ensuring(Effect.sync(() => void transactionDepth--)),
    );
  };

  const tx: any = {
    store,
    query,
    reads,
    ...writers,
    transaction: runTransaction,
  };

  const flagPoolUse = (operation: string) => {
    if (transactionDepth > 0)
      violations.push(new Error(`Pool ${operation} used while a transaction is open`));
  };

  const poolWrite = (operation: string) => flagPoolUse(operation);
  const poolRead = (operation: string) => flagPoolUse(operation);

  const poolQuery = Object.fromEntries(
    Object.entries(query).map(([key, value]) => [
      key,
      {
        findFirst: (...args: any[]) => {
          poolRead("query.findFirst");
          return (value as any).findFirst(...args);
        },
        findMany: (...args: any[]) => {
          poolRead("query.findMany");
          return (value as any).findMany(...args);
        },
      },
    ]),
  );

  const db: any = {
    store,
    query: poolQuery,
    writes,
    reads,
    transactionViolations: violations,
    insert: (table: any) => {
      poolWrite("insert");
      return writers.insert(table);
    },
    update: (table: any) => {
      poolWrite("update");
      return writers.update(table);
    },
    delete: (table: any) => {
      poolWrite("delete");
      return writers.delete(table);
    },
    failNextWrite: (
      operation: WriteOperation,
      table: string,
      options: { readonly occurrence?: number; readonly error?: unknown } = {},
    ) => {
      failures.push({
        operation,
        table,
        remaining: options.occurrence ?? 1,
        error: options.error ?? new Error(`Injected ${operation} failure for ${table}`),
      });

      return db;
    },
    select: (fields?: any) => {
      poolRead("select");
      return new SelectBuilder(store, fields, recordRead);
    },
    // The fake cannot execute arbitrary SQL. A caller that wants the set-based
    // policy aggregate must opt in explicitly; otherwise it uses the resolver.
    execute: () => {
      throw new Error("raw SQL not supported by the in-memory test store");
    },
    // The production Db wraps this work in one transaction. The fake applies
    // writes lazily and restores the previous rows on failure, so rollback and
    // failure-injection paths are observable without a database.
    transaction: runTransaction,
  };

  return db;
};

// SAFETY: tests provide every service layer before running, so no requirements
// remain at the boundary; `any` keeps the call sites free of layer plumbing.
export const runEffect = async <A, E>(
  effect: Effect.Effect<A, E, any> | Promise<Effect.Effect<A, E, any>>,
) => Effect.runPromise((await effect) as Effect.Effect<A, E, never>);

export const makeHttpHandler = <A, E, R>(layer: Layer.Layer<A, E, R>) =>
  // SAFETY: these contract tests provide the service and HTTP platform layers;
  // the cast only removes Effect's request-context requirement at the boundary.
  HttpRouter.toWebHandler(layer as Layer.Layer<HttpRouter.HttpRouter>).handler;

export const requireField = <T extends object, K extends string>(
  value: T,
  field: K,
  // oxlint-disable-next-line quality/no-unsafe-dictionary-type -- The requested discriminant is validated at runtime.
): T & { readonly [P in K]: any } => {
  if (!(field in value)) throw new Error(`Expected fixture field ${field}`);

  // oxlint-disable-next-line quality/no-unsafe-dictionary-type -- The requested discriminant is validated at runtime.
  return value as T & { readonly [P in K]: any };
};

export const request = (
  headers: Record<string, string> = {},
): HttpServerRequest.HttpServerRequest =>
  HttpServerRequest.fromWeb(new Request("https://enterprise.test/", { headers }));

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
