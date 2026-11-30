import { Option, Schema } from "effect";

/**
 * Minimal Cloudflare D1 HTTP client for Node-only operator scripts.
 *
 * Workers use the `DB` binding; cutover tools (licence issuance, import and
 * entitlement reconciliation) run outside the Worker and use the same D1
 * database through the REST API. Keeping this tiny and dependency-free means a
 * script can run from CI without loading the Worker bundle.
 */

export type D1HttpConfig = {
  readonly accountId: string;
  readonly databaseId: string;
  readonly apiToken: string;
  /** Test seam. */
  readonly fetch?: typeof globalThis.fetch;
  readonly apiBase?: string;
};

export type D1Scalar = string | number | boolean | null;
export type D1Row = Readonly<Record<string, Schema.Json>>;

export type D1QueryResult = {
  readonly rows: ReadonlyArray<D1Row>;
  readonly changes: number;
};

export class D1HttpError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "D1HttpError";
  }
}

const isObject = (value: Schema.Json): value is Readonly<Record<string, Schema.Json>> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

const jsonOf = (value: unknown): Schema.Json | undefined =>
  Option.getOrUndefined(Schema.decodeUnknownOption(Schema.Json)(value));

const resultOf = (value: Schema.Json, operation: string): D1QueryResult => {
  if (!isObject(value)) throw new D1HttpError(`${operation}: malformed D1 result`);

  if (value.success === false) {
    const errors = value.errors;

    throw new D1HttpError(
      `${operation}: ${Array.isArray(errors) ? errors.map(String).join("; ") : "D1 rejected the query"}`,
    );
  }

  const rows = Array.isArray(value.results)
    ? value.results.flatMap((row) => {
        const decoded = jsonOf(row);

        return decoded !== undefined && isObject(decoded) ? [decoded] : [];
      })
    : [];

  const meta = value.meta;

  return {
    rows,
    changes:
      isObject(meta) && typeof meta.changes === "number" && Number.isFinite(meta.changes)
        ? meta.changes
        : 0,
  };
};

const execute = async (
  config: D1HttpConfig,
  body: Schema.Json,
  operation: string,
): Promise<ReadonlyArray<D1QueryResult>> => {
  const base = config.apiBase ?? "https://api.cloudflare.com/client/v4";
  const url = `${base.replace(/\/+$/, "")}/accounts/${encodeURIComponent(config.accountId)}/d1/database/${encodeURIComponent(config.databaseId)}/query`;
  const send = config.fetch ?? globalThis.fetch;

  const response = await send(url, {
    method: "POST",
    headers: {
      authorization: `Bearer ${config.apiToken}`,
      "content-type": "application/json",
    },
    body: JSON.stringify(body),
  });

  const decoded = jsonOf(await response.json());

  if (!response.ok || decoded === undefined || !isObject(decoded))
    throw new D1HttpError(`${operation}: D1 HTTP ${response.status}`);

  if (decoded.success !== true || !Array.isArray(decoded.result))
    throw new D1HttpError(`${operation}: D1 returned an unsuccessful response`);

  return decoded.result.map((entry) => {
    const value = jsonOf(entry);

    if (value === undefined) throw new D1HttpError(`${operation}: malformed D1 response`);

    return resultOf(value, operation);
  });
};

export const d1Query = async (
  config: D1HttpConfig,
  sql: string,
  params: ReadonlyArray<D1Scalar> = [],
): Promise<D1QueryResult> => {
  const results = await execute(config, { sql, params }, "D1 query");

  return results[0] ?? { rows: [], changes: 0 };
};

export const d1Batch = async (
  config: D1HttpConfig,
  statements: ReadonlyArray<{ readonly sql: string; readonly params?: ReadonlyArray<D1Scalar> }>,
): Promise<ReadonlyArray<D1QueryResult>> => {
  if (statements.length === 0) return [];

  return execute(
    config,
    {
      batch: statements.map((statement) => ({
        sql: statement.sql,
        params: statement.params ?? [],
      })),
    },
    "D1 batch",
  );
};

/** Resolve the standard Cloudflare environment used by the deploy workflow. */
export const d1HttpConfigFromEnv = (
  env: Readonly<Record<string, string | undefined>> = process.env,
): D1HttpConfig | undefined => {
  const accountId = env.CLOUDFLARE_ACCOUNT_ID?.trim();
  const databaseId = env.MATTRAX_SERVICES_D1_ID?.trim();
  const apiToken = env.CLOUDFLARE_API_TOKEN?.trim();

  const apiBase = env.CLOUDFLARE_API_BASE?.trim();

  return accountId && databaseId && apiToken
    ? { accountId, databaseId, apiToken, ...(apiBase ? { apiBase } : {}) }
    : undefined;
};
