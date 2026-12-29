import type { SignInProvider, TenantCreation } from "~/lib/api/api";
import { newUlid } from "~/lib/api/ulid";

export const MATTRAX_PROVIDER = "mattrax";

export type TenantGrant = { grant: string; tenantId: string; name: string };

export function newTenantId(now = Date.now()): string {
  return `tnt_${newUlid(now)}`;
}

export function canCreateTenants(creation: TenantCreation): boolean {
  return creation.services || creation.secret;
}

export function accountGenesis(tenantId: string, name: string, subject: string) {
  return {
    tenant: {
      id: tenantId,
      name,
      access: [{ role: "administrator", provider: MATTRAX_PROVIDER, subject }],
    },
  };
}

export function servicesUrl(mattrax: SignInProvider | null): string | null {
  if (!mattrax) return null;
  const match = /^oidc:(.+)#[^#]*$/.exec(mattrax.identity);
  if (!match?.[1]) return null;
  try {
    return new URL(match[1]).origin;
  } catch {
    return null;
  }
}

export function servicesTenantUrl(services: string, keyId: string, tenantId: string): string {
  return new URL(
    `/services/t/${encodeURIComponent(keyId)}/${encodeURIComponent(tenantId)}`,
    services,
  ).toString();
}

export function tenantGrantUrl(input: {
  services: string;
  serverKey: string;
  tenantId: string;
  name: string;
}): string {
  const url = new URL("/services/tenant-grant", input.services);
  url.search = new URLSearchParams({
    server_key: input.serverKey,
    tenant_id: input.tenantId,
    name: input.name,
  }).toString();
  return url.toString();
}

export function readTenantGrant(hash: string): TenantGrant | null {
  const fields = new URLSearchParams(hash.replace(/^#/, ""));
  const grant = fields.get("grant");
  const tenantId = fields.get("tenant_id");
  const name = fields.get("name");
  if (!grant || !tenantId || !name) return null;
  return { grant, tenantId, name };
}
