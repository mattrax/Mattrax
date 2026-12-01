import { Option, Schema } from "effect";

const ColumnVisibility = Schema.Record(Schema.String, Schema.Boolean);
const decodeVisibility = Schema.decodeUnknownOption(ColumnVisibility);

/** Key shared by the reader and the persisted column signal. */
export const tableColumnVisibilityKey = (key: string): string => `mattrax:table:${key}:columns`;

/** Decode a stored visibility record; undefined for anything malformed. */
export function decodeTableColumnVisibility(
  raw: string | null,
): Record<string, boolean> | undefined {
  if (raw === null) return undefined;

  try {
    return Option.getOrUndefined(decodeVisibility(JSON.parse(raw)));
  } catch {
    return undefined;
  }
}

/** Read a table's persisted column visibility with a safe empty fallback. */
export function readTableColumnVisibility(key: string | undefined): Record<string, boolean> {
  if (!key || typeof localStorage === "undefined") return {};

  try {
    return decodeTableColumnVisibility(localStorage.getItem(tableColumnVisibilityKey(key))) ?? {};
  } catch {
    return {};
  }
}
