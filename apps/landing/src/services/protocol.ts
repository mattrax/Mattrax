import type { AccessKind, PublishedAccess } from "./matching";
import { accessValue } from "./matching";
import { normaliseOrigin } from "./common";
import { displayTenantName, parseTenantId } from "./tokens";

export const REQUEST_TIMEOUT_MS = 10_000;
export const MAX_TENANTS = 1000;
export const MAX_ACCESS_ENTRIES = 1000;
export const MAX_PERMISSIONS = 64;
export const MAX_SERVER_ACCESS_ENTRIES = 10_000;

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

export interface TenantLimit {
  readonly tenant_id: string;
  readonly limit: number | null;
  readonly version: number;
}

export interface HelloReply {
  readonly hosted: boolean;
  readonly claimed: boolean;
  readonly claim_url?: string;
  readonly limits: readonly TenantLimit[];
}

export interface PublishedTenant {
  readonly id: string;
  readonly name: string;
  readonly deleted: boolean;
  readonly access: readonly PublishedAccess[];
}

export interface ApnsSign {
  readonly tenant_id: string;
  readonly csr: string;
}

export interface ApnsSignReply {
  readonly plist: string;
}

export type SetLimit = TenantLimit;

export interface Authorize {
  readonly id_token: string;
  readonly tenant_id: string;
  readonly permission: string;
  readonly action: string;
}

export interface AuthorizeReply {
  readonly allowed: boolean;
}

export interface TenantUsage {
  readonly tenant_id: string;
  readonly active_devices: number;
}

export interface UsageReply {
  readonly tenants: readonly TenantUsage[];
}

export type CloudRequest =
  | { readonly type: "set_limit"; readonly body: SetLimit }
  | { readonly type: "usage"; readonly body: Record<string, never> }
  | { readonly type: "authorize"; readonly body: Authorize };

export interface CloudReplies {
  readonly set_limit: Record<string, never>;
  readonly usage: UsageReply;
  readonly authorize: AuthorizeReply;
}

const isObject = (value: unknown): value is JsonObject => typeof value === "object" && value !== null && !Array.isArray(value);

const keysAre = (value: JsonObject, required: readonly string[], optional: readonly string[] = []) =>
  required.every((key) => key in value) && Object.keys(value).every((key) => required.includes(key) || optional.includes(key));

const isString = (value: unknown, max: number): value is string => typeof value === "string" && value.length > 0 && value.length <= max;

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
const ACCESS_KINDS: readonly AccessKind[] = ["subject", "email", "email_domain"];

function parseAccess(value: unknown): PublishedAccess | null {
  if (!isObject(value)) return null;
  const kinds = ACCESS_KINDS.filter((kind) => kind in value);
  const kind = kinds[0];
  if (kinds.length !== 1 || kind === undefined || !keysAre(value, [kind, "permissions"])) return null;
  const raw = value[kind];
  if (!isString(raw, 320)) return null;
  if (kind === "email" && !raw.includes("@")) return null;
  if (kind === "email_domain" && raw.includes("@")) return null;
  const permissions = value.permissions;
  if (!Array.isArray(permissions) || permissions.length > MAX_PERMISSIONS) return null;
  if (!permissions.every((permission): permission is string => isString(permission, 64) && PERMISSION.test(permission))) return null;
  return { kind, value: accessValue(kind, raw), permissions: [...new Set(permissions)].sort() };
}

function parseTenant(value: unknown): PublishedTenant | null {
  if (!isObject(value) || !keysAre(value, ["id", "name", "deleted", "access"])) return null;
  const id = typeof value.id === "string" ? parseTenantId(value.id) : null;
  const name = typeof value.name === "string" ? displayTenantName(value.name) : null;
  if (!id || !name || typeof value.deleted !== "boolean" || !Array.isArray(value.access) || value.access.length > MAX_ACCESS_ENTRIES) return null;
  const access: PublishedAccess[] = [];
  for (const entry of value.access) {
    const parsed = parseAccess(entry);
    if (!parsed) return null;
    access.push(parsed);
  }
  return { id, name, deleted: value.deleted, access };
}

export function parseTenants(body: unknown): readonly PublishedTenant[] | null {
  if (!isObject(body) || !keysAre(body, ["tenants"]) || !Array.isArray(body.tenants) || body.tenants.length > MAX_TENANTS) return null;
  const tenants: PublishedTenant[] = [];
  const seen = new Set<string>();
  for (const entry of body.tenants) {
    const tenant = parseTenant(entry);
    if (!tenant || seen.has(tenant.id)) return null;
    seen.add(tenant.id);
    tenants.push(tenant);
  }
  return tenants;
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
    const devices = entry.active_devices;
    if (!tenantId || typeof devices !== "number" || !Number.isSafeInteger(devices) || devices < 0) return null;
    tenants.push({ tenant_id: tenantId, active_devices: devices });
  }
  return { tenants };
}

const cloudReplyParsers: { readonly [K in keyof CloudReplies]: (value: JsonObject) => CloudReplies[K] | null } = {
  set_limit: (value) => (keysAre(value, []) ? {} : null),
  authorize: (value) => (keysAre(value, ["allowed"]) && typeof value.allowed === "boolean" ? { allowed: value.allowed } : null),
  usage: parseUsage,
};

export function parseCloudReply<T extends keyof CloudReplies>(type: T, value: unknown): CloudReplies[T] | null {
  return isObject(value) ? cloudReplyParsers[type](value) : null;
}

const accessJson = (entry: PublishedAccess): JsonObject => ({ [entry.kind]: entry.value, permissions: [...entry.permissions] });

export function tenantsBody(tenants: readonly PublishedTenant[]): JsonObject {
  return { tenants: tenants.map((tenant) => ({ id: tenant.id, name: tenant.name, deleted: tenant.deleted, access: tenant.access.map(accessJson) })) };
}

export function helloReplyBody(reply: HelloReply): JsonObject {
  return {
    hosted: reply.hosted,
    claimed: reply.claimed,
    ...(reply.claim_url === undefined ? null : { claim_url: reply.claim_url }),
    limits: reply.limits.map((limit) => ({ tenant_id: limit.tenant_id, limit: limit.limit, version: limit.version })),
  };
}

export const challengeFrame = (nonce: string): Challenge => ({ type: "challenge", nonce });
export const requestFrame = (id: string, request: CloudRequest) => ({ id, type: request.type, body: request.body });
export const okFrame = (id: string, ok: unknown) => ({ id, ok });
export const errorFrame = (id: string, error: ErrorBody) => ({ id, error: { code: error.code, message: error.message } });
