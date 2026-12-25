import type { ClientDiscovery } from "@better-auth/oauth-provider";
import type { GenericEndpointContext } from "better-auth";
import { isServerOrigin } from "./common";

export const SERVER_SCOPES = ["openid", "email", "profile", "offline_access"];

const DISCOVERY_ID = "mattrax-server";

const serverClient = (clientId: string) => ({
  clientId,
  clientDiscoveryId: DISCOVERY_ID,
  name: clientId === "https://manage.mattrax.app" ? "Mattrax Cloud" : "Mattrax server",
  uri: clientId,
  redirectUris: [`${clientId}/auth/sso/callback`],
  scopes: SERVER_SCOPES,
  tokenEndpointAuthMethod: "none" as const,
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
      data: { ...serverClient(clientId), createdAt: now, updatedAt: now },
    });
  } catch (error) {
    const existing = await context.context.adapter.findOne<{ createdAt?: Date; updatedAt?: Date; clientDiscoveryId?: string | null }>({ model: "oauthClient", where });
    if (existing?.clientDiscoveryId !== DISCOVERY_ID) throw error;
    return existing;
  }
};

export const mattraxServerDiscovery: ClientDiscovery = {
  id: DISCOVERY_ID,
  matches: (clientId) => isServerOrigin(clientId),
  resolve: async (context, clientId, existing) => {
    if (!isServerOrigin(clientId)) return null;
    const row = existing ?? (await stored(context, clientId));
    return { ...serverClient(clientId), type: "web", createdAt: row.createdAt, updatedAt: row.updatedAt };
  },
};
