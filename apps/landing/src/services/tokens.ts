export const TENANT_GRANT_TYP = "mattrax-tenant-grant+jwt";
export const AUTHORIZE_TYP = "mattrax-authorize+jwt";
export const TENANT_GRANT_TTL_SECONDS = 600;
export const ID_TOKEN_TTL_SECONDS = 300;
export const MTTX_CLIENT_ID = "mttx";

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

export interface Account {
  readonly id: string;
  readonly name: string;
  readonly email: string;
  readonly emailVerified: boolean;
}

export type Claim = string | number | boolean | readonly string[];

export interface SignedTokenRequest {
  readonly claims: Readonly<Record<string, Claim>>;
  readonly typ?: string;
}

export function tenantGrantToken(input: {
  readonly issuer: string;
  readonly server: string;
  readonly serverKey: string;
  readonly tenantId: string;
  readonly account: Account;
  readonly now: number;
}): SignedTokenRequest {
  return {
    typ: TENANT_GRANT_TYP,
    claims: {
      iss: input.issuer,
      aud: input.server,
      server_key: input.serverKey,
      tenant_id: input.tenantId,
      sub: input.account.id,
      email: input.account.email,
      email_verified: input.account.emailVerified,
      iat: input.now,
      exp: input.now + TENANT_GRANT_TTL_SECONDS,
    },
  };
}

export function idToken(input: {
  readonly issuer: string;
  readonly audience: string;
  readonly account: Account;
  readonly now: number;
  readonly typ?: string;
}): SignedTokenRequest {
  return {
    ...(input.typ === undefined ? null : { typ: input.typ }),
    claims: {
      iss: input.issuer,
      aud: input.audience,
      sub: input.account.id,
      email: input.account.email,
      email_verified: input.account.emailVerified,
      name: input.account.name,
      iat: input.now,
      exp: input.now + ID_TOKEN_TTL_SECONDS,
    },
  };
}

export function tenantGrantRedirect(input: {
  readonly server: string;
  readonly grant: string;
  readonly tenantId: string;
  readonly name: string;
}): string {
  const fragment = [
    ["grant", input.grant],
    ["tenant_id", input.tenantId],
    ["name", input.name],
  ]
    .map(([key, value]) => `${key}=${encodeURIComponent(value)}`)
    .join("&");
  return `${new URL("/new", input.server).toString()}#${fragment}`;
}