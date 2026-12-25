import type { ClientDiscovery } from "@better-auth/oauth-provider";
import type { GenericEndpointContext } from "better-auth";
import { isKeyId } from "./signing";

export const SERVER_SCOPES = ["openid", "email", "profile", "offline_access"];

const DISCOVERY_ID = "mattrax-server";

const base64url = (bytes: ArrayBuffer) => btoa(String.fromCharCode(...new Uint8Array(bytes))).replaceAll("+", "-").replaceAll("/", "_").replace(/=+$/, "");

export async function serverClientSecret(secret: string, keyId: string): Promise<string> {
  const key = await crypto.subtle.importKey("raw", new TextEncoder().encode(secret), { name: "HMAC", hash: "SHA-256" }, false, ["sign"]);
  return base64url(await crypto.subtle.sign("HMAC", key, new TextEncoder().encode(`mattrax sso client secret\n${keyId}`)));
}

const hashed = async (clientSecret: string) => base64url(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(clientSecret)));

const serverClient = (clientId: string, origin: string | null) => ({
  clientId,
  clientDiscoveryId: DISCOVERY_ID,
  name: "Mattrax server",
  ...(origin === null ? null : { uri: origin }),
  redirectUris: origin === null ? [] : [`${origin}/auth/sso/callback`],
  scopes: SERVER_SCOPES,
  tokenEndpointAuthMethod: "client_secret_basic" as const,
  grantTypes: ["authorization_code" as const, "refresh_token" as const],
  responseTypes: ["code" as const],
  disabled: false,
});

const stored = async (context: GenericEndpointContext, clientId: string) => {
  const now = new Date(Math.floor(Date.now() / 1000) * 1000);
  const where = [{ field: "clientId", value: clientId }];
  try {
    return await context.context.adapter.create<{ createdAt?: Date; updatedAt?: Date }>({
      model: "oauthClient",
      data: { ...serverClient(clientId, null), createdAt: now, updatedAt: now },
    });
  } catch (error) {
    const existing = await context.context.adapter.findOne<{ createdAt?: Date; updatedAt?: Date; clientDiscoveryId?: string | null }>({ model: "oauthClient", where });
    if (existing?.clientDiscoveryId !== DISCOVERY_ID) throw error;
    return existing;
  }
};

/**
 * Every server key is a Mattrax SSO client: its ID is the key ID, its secret is
 * derived from Cloud Services' secret and handed over in `hello`, and its only
 * redirect URI is under the origin the key's live connection announced.
 */
export const mattraxServerDiscovery = (deps: { readonly secret: string; readonly originOf: (keyId: string) => Promise<string | null> }): ClientDiscovery => ({
  id: DISCOVERY_ID,
  matches: (clientId) => isKeyId(clientId),
  resolve: async (context, clientId, existing) => {
    if (!isKeyId(clientId)) return null;
    const row = existing ?? (await stored(context, clientId));
    const [origin, clientSecret] = await Promise.all([deps.originOf(clientId), serverClientSecret(deps.secret, clientId).then(hashed)]);
    return { ...serverClient(clientId, origin), clientSecret, type: "web", createdAt: row.createdAt, updatedAt: row.updatedAt };
  },
});
