const TENANT_PREFIX = "tnt_";
const CROCKFORD = /^[0-7][0-9A-HJKMNP-TV-Z]{25}$/;

export function parseTenantId(value: string): string | null {
  if (!value.startsWith(TENANT_PREFIX)) return null;
  const ulid = value.slice(TENANT_PREFIX.length).toUpperCase();
  return CROCKFORD.test(ulid) ? `${TENANT_PREFIX}${ulid}` : null;
}

const hasControlCharacter = (value: string) =>
  Array.from(value).some((character) => {
    const code = character.codePointAt(0) ?? 0;
    return code < 0x20 || code === 0x7f;
  });

export function displayTenantName(value: string): string | null {
  const trimmed = value.trim();
  if (trimmed.length < 1 || trimmed.length > 128) return null;
  return hasControlCharacter(trimmed) ? null : trimmed;
}
