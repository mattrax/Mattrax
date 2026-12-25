import { normaliseOrigin } from "./common";
import { displayTenantName, parseTenantId } from "./tokens";

export const REQUEST_TIMEOUT_MS = 10_000;
export const MAX_TENANTS = 1000;
export const MAX_PERMISSIONS = 64;
export const MAX_ID_TOKEN_LENGTH = 16 * 1024;

export type Json = null | boolean | number | string | readonly Json[] | JsonObject;

export interface JsonObject {
  readonly [key: string]: Json;
}

export interface Challenge {
  readonly type: "challenge";
  readonly nonce: string;
}

export interface Auth {
  readonly type: "auth";
  readonly public_key: string;
  readonly signature: string;
}

export interface RequestFrame {
  readonly kind: "request";
  readonly id: string;
  readonly type: string;
  readonly body: unknown;
}

export interface OkFrame {
  readonly kind: "ok";
  readonly id: string;
  readonly ok: unknown;
}

export interface ErrorBody {
  readonly code: string;
  readonly message: string;
}

export interface ErrorFrame {
  readonly kind: "error";
  readonly id: string;
  readonly error: ErrorBody;
}

export type Frame = ({ readonly kind: "auth" } & Auth) | RequestFrame | OkFrame | ErrorFrame;

export interface Hello {
  readonly origin: string;
  readonly version: string;
}

export interface Limits {
  readonly version: number;
  readonly limit: number | null;
  readonly exempt: readonly string[];
}

export interface HelloReply {
  readonly limits: Limits;
}

export interface SignedIn {
  readonly id_token: string;
}

export interface Purged {
  readonly tenant_id: string;
}

export interface ApnsSign {
  readonly tenant_id: string;
  readonly csr: string;
}

export interface ApnsSignReply {
  readonly plist: string;
}

export interface AccessAccount {
  readonly sub: string;
  readonly email: string;
  readonly email_verified: boolean;
  readonly name: string;
}

export interface AccessRequest {
  readonly account: AccessAccount;
}

export interface TenantAccess {
  readonly tenant_id: string;
  readonly name: string;
  readonly permissions: readonly string[];
}

export interface AccessReply {
  readonly tenants: readonly TenantAccess[];
}

export interface TenantUsage {
  readonly tenant_id: string;
  readonly active_devices: number;
}

export interface UsageReply {
  readonly tenants: readonly TenantUsage[];
}

export type CloudRequest =
  | { readonly type: "limits"; readonly body: Limits }
  | { readonly type: "usage"; readonly body: Record<string, never> }
  | { readonly type: "access"; readonly body: AccessRequest };

export interface CloudReplies {
  readonly limits: Record<string, never>;
  readonly usage: UsageReply;
  readonly access: AccessReply;
}

const isObject = (value: unknown): value is JsonObject => typeof value === "object" && value !== null && !Array.isArray(value);

const keysAre = (value: JsonObject, required: readonly string[], optional: readonly string[] = []) =>
  required.every((key) => key in value) && Object.keys(value).every((key) => required.includes(key) || optional.includes(key));

const isString = (value: unknown, max: number): value is string => typeof value === "string" && value.length > 0 && value.length <= max;

const isCount = (value: unknown): value is number => typeof value === "number" && Number.isSafeInteger(value) && value >= 0;

export function parseFrame(text: string): Frame | null {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return null;
  }
  if (!isObject(value)) return null;
  if (value.type === "auth" && keysAre(value, ["type", "public_key", "signature"])) {
    if (!isString(value.public_key, 8192) || !isString(value.signature, 8192)) return null;
    return { kind: "auth", type: "auth", public_key: value.public_key, signature: value.signature };
  }
  if (!isString(value.id, 128)) return null;
  if (keysAre(value, ["id", "type", "body"]) && isString(value.type, 64)) return { kind: "request", id: value.id, type: value.type, body: value.body };
  if (keysAre(value, ["id", "ok"])) return { kind: "ok", id: value.id, ok: value.ok };
  if (keysAre(value, ["id", "error"]) && isObject(value.error) && typeof value.error.code === "string" && typeof value.error.message === "string") {
    return { kind: "error", id: value.id, error: { code: value.error.code, message: value.error.message } };
  }
  return null;
}

export function parseHello(body: unknown): Hello | null {
  if (!isObject(body) || !keysAre(body, ["origin", "version"])) return null;
  if (!isString(body.origin, 512) || !isString(body.version, 64)) return null;
  const origin = normaliseOrigin(body.origin);
  return origin ? { origin, version: body.version } : null;
}

const PERMISSION = /^[a-z][a-z0-9._-]*(:[a-z0-9._-]+)*$/;

export function parseSignedIn(body: unknown): SignedIn | null {
  if (!isObject(body) || !keysAre(body, ["id_token"]) || !isString(body.id_token, MAX_ID_TOKEN_LENGTH)) return null;
  return { id_token: body.id_token };
}

export function parsePurged(body: unknown): Purged | null {
  if (!isObject(body) || !keysAre(body, ["tenant_id"])) return null;
  const tenantId = typeof body.tenant_id === "string" ? parseTenantId(body.tenant_id) : null;
  return tenantId ? { tenant_id: tenantId } : null;
}

export function parseApnsSign(body: unknown): ApnsSign | null {
  if (!isObject(body) || !keysAre(body, ["tenant_id", "csr"])) return null;
  const tenantId = typeof body.tenant_id === "string" ? parseTenantId(body.tenant_id) : null;
  if (!tenantId || !isString(body.csr, 32 * 1024)) return null;
  return { tenant_id: tenantId, csr: body.csr };
}

function parseUsage(value: JsonObject): UsageReply | null {
  if (!keysAre(value, ["tenants"]) || !Array.isArray(value.tenants)) return null;
  const tenants: TenantUsage[] = [];
  for (const entry of value.tenants) {
    if (!isObject(entry) || !keysAre(entry, ["tenant_id", "active_devices"])) return null;
    const tenantId = typeof entry.tenant_id === "string" ? parseTenantId(entry.tenant_id) : null;
    if (!tenantId || !isCount(entry.active_devices)) return null;
    tenants.push({ tenant_id: tenantId, active_devices: entry.active_devices });
  }
  return { tenants };
}

function parseTenantAccess(value: unknown): TenantAccess | null {
  if (!isObject(value) || !keysAre(value, ["tenant_id", "name", "permissions"])) return null;
  const tenantId = typeof value.tenant_id === "string" ? parseTenantId(value.tenant_id) : null;
  const name = typeof value.name === "string" ? displayTenantName(value.name) : null;
  const permissions = value.permissions;
  if (!tenantId || !name || !Array.isArray(permissions) || permissions.length > MAX_PERMISSIONS) return null;
  if (!permissions.every((permission): permission is string => isString(permission, 64) && PERMISSION.test(permission))) return null;
  return { tenant_id: tenantId, name, permissions: [...new Set(permissions)].sort() };
}

function parseAccessReply(value: JsonObject): AccessReply | null {
  if (!keysAre(value, ["tenants"]) || !Array.isArray(value.tenants) || value.tenants.length > MAX_TENANTS) return null;
  const tenants: TenantAccess[] = [];
  const seen = new Set<string>();
  for (const entry of value.tenants) {
    const tenant = parseTenantAccess(entry);
    if (!tenant || seen.has(tenant.tenant_id)) return null;
    seen.add(tenant.tenant_id);
    tenants.push(tenant);
  }
  return { tenants };
}

const cloudReplyParsers: { readonly [K in keyof CloudReplies]: (value: JsonObject) => CloudReplies[K] | null } = {
  limits: (value) => (keysAre(value, []) ? {} : null),
  usage: parseUsage,
  access: parseAccessReply,
};

export function parseCloudReply<T extends keyof CloudReplies>(type: T, value: unknown): CloudReplies[T] | null {
  return isObject(value) ? cloudReplyParsers[type](value) : null;
}

export const limitsBody = (limits: Limits): JsonObject => ({ version: limits.version, limit: limits.limit, exempt: [...limits.exempt] });

export const helloReplyBody = (reply: HelloReply): JsonObject => ({ limits: limitsBody(reply.limits) });

export const challengeFrame = (nonce: string): Challenge => ({ type: "challenge", nonce });
export const requestFrame = (id: string, request: CloudRequest) => ({ id, type: request.type, body: request.body });
export const okFrame = (id: string, ok: unknown) => ({ id, ok });
export const errorFrame = (id: string, error: ErrorBody) => ({ id, error: { code: error.code, message: error.message } });
