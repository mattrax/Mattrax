const needsQuotes = /[\s",\\]/u;
export const quoteFilterValue = (value: string): string => {
  const trimmed = value.trim();
  if (!needsQuotes.test(trimmed)) return trimmed;
  return `"${trimmed.replaceAll("\\", String.raw`\\`).replaceAll('"', String.raw`\"`)}"`;
};
export const unquoteFilterValue = (value: string): string => {
  if (value.length < 2 || !value.startsWith('"') || !value.endsWith('"')) return value;
  const inner = value.slice(1, -1);
  let result = "";
  for (let index = 0; index < inner.length; index++) {
    const character = inner[index];
    if (character === "\\" && (inner[index + 1] === "\\" || inner[index + 1] === '"')) { result += inner[index + 1]; index += 1; }
    else result += character;
  }
  return result;
};
export const splitFilterValues = (text: string): string[] => {
  const parts: string[] = [];
  let current = ""; let quoted = false; let escaped = false;
  for (const character of text) {
    if (escaped) { current += character; escaped = false; }
    else if (character === "\\") { current += character; escaped = true; }
    else if (character === '"') { quoted = !quoted; current += character; }
    else if (character === "," && !quoted) { parts.push(current); current = ""; }
    else current += character;
  }
  parts.push(current);
  const values: string[] = [];
  for (const part of parts) {
    const value = unquoteFilterValue(part.trim());
    if (value !== "") values.push(value);
  }
  return values;
};
export const formatFilterValues = (values: ReadonlyArray<string>): string =>
  values.filter((value) => value.trim() !== "").map(quoteFilterValue).join(", ");
export const firstFilterValue = (values: ReadonlyArray<string>): string[] => {
  for (const value of values) if (value.trim() !== "") return [value];
  return [];
};
export const normaliseNumericFilterValues = (values: ReadonlyArray<string>): string[] => {
  const result: string[] = []; const seen = new Set<string>();
  for (const value of values) {
    const trimmed = value.trim();
    if (trimmed === "") continue;
    const parsed = Number(trimmed);
    if (!Number.isFinite(parsed)) continue;
    const canonical = String(parsed);
    if (seen.has(canonical)) continue;
    seen.add(canonical); result.push(canonical);
  }
  return result;
};
export type FilterValueField = { kind: "text" | "number" | "select" | "date"; multiple?: boolean };
export const isMultiFilterValue = (field: FilterValueField, operator: string): boolean =>
  operator === "in" || (field.kind === "select" && field.multiple === true);
export const normaliseFilterValues = (field: FilterValueField, operator: string, values: string[]): string[] =>
  field.kind === "number" && isMultiFilterValue(field, operator) ? normaliseNumericFilterValues(values) : values;
export const normaliseFilterOperatorValues = (field: FilterValueField, nextOperator: string, values: ReadonlyArray<string>): string[] => {
  const next = isMultiFilterValue(field, nextOperator) ? [...values] : firstFilterValue(values);
  return normaliseFilterValues(field, nextOperator, next);
};
