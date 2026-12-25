import type { JsonObject } from "./protocol";

export const TENANT_GRANT_TYP = "mattrax-tenant-grant+jwt";
export const TENANT_GRANT_TTL_SECONDS = 600;
export const ID_TOKEN_TTL_SECONDS = 300;
export const SIGNED_IN_MAX_AGE_SECONDS = 600;
export const CLOCK_SKEW_SECONDS = 60;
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
}): SignedTokenRequest {
  return {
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

export interface CloudKey extends JsonWebKey {
  readonly kid?: string;
}

export interface VerifiedIdToken {
  readonly sub: string;
  readonly audiences: readonly string[];
  readonly issuedAt: number;
}

const decodeSegment = (segment: string): Uint8Array<ArrayBuffer> | null => {
  if (!/^[A-Za-z0-9_-]*$/.test(segment)) return null;
  try {
    const binary = atob(segment.replaceAll("-", "+").replaceAll("_", "/").padEnd(Math.ceil(segment.length / 4) * 4, "="));
    return Uint8Array.from(binary, (char) => char.charCodeAt(0));
  } catch {
    return null;
  }
};

const decodeJson = (segment: string): JsonObject | null => {
  const bytes = decodeSegment(segment);
  if (!bytes) return null;
  try {
    const value: unknown = JSON.parse(new TextDecoder().decode(bytes));
    return typeof value === "object" && value !== null && !Array.isArray(value) ? (value as JsonObject) : null;
  } catch {
    return null;
  }
};

export async function verifyCloudIdToken(token: string, keys: readonly CloudKey[], issuer: string): Promise<VerifiedIdToken | null> {
  const [headerPart, payloadPart, signaturePart, ...rest] = token.split(".");
  if (headerPart === undefined || payloadPart === undefined || signaturePart === undefined || rest.length > 0) return null;
  const header = decodeJson(headerPart);
  const payload = decodeJson(payloadPart);
  const signature = decodeSegment(signaturePart);
  if (!header || !payload || !signature || header.alg !== "ES256" || typeof header.kid !== "string") return null;
  if (header.typ !== undefined && header.typ !== "JWT") return null;
  const jwk = keys.find((key) => key.kid === header.kid);
  if (!jwk || jwk.kty !== "EC" || jwk.crv !== "P-256") return null;
  let valid: boolean;
  try {
    const key = await crypto.subtle.importKey("jwk", { kty: jwk.kty, crv: jwk.crv, x: jwk.x, y: jwk.y }, { name: "ECDSA", namedCurve: "P-256" }, false, ["verify"]);
    valid = await crypto.subtle.verify({ name: "ECDSA", hash: "SHA-256" }, key, signature, new TextEncoder().encode(`${headerPart}.${payloadPart}`));
  } catch {
    return null;
  }
  if (!valid || payload.iss !== issuer || typeof payload.sub !== "string" || payload.sub.length === 0 || typeof payload.iat !== "number") return null;
  const aud = payload.aud;
  const audiences = typeof aud === "string" ? [aud] : Array.isArray(aud) ? aud.flatMap((entry) => (typeof entry === "string" ? [entry] : [])) : [];
  return audiences.length > 0 ? { sub: payload.sub, audiences, issuedAt: payload.iat } : null;
}

export const freshlyIssued = (issuedAt: number, now: number) => issuedAt <= now + CLOCK_SKEW_SECONDS && now - issuedAt <= SIGNED_IN_MAX_AGE_SECONDS;
