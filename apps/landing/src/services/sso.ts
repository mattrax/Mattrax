import type { ClientDiscovery } from "@better-auth/oauth-provider";
import { isServerOrigin } from "./common";

export const SERVER_SCOPES = ["openid", "email", "profile", "offline_access"];

export const mattraxServerDiscovery: ClientDiscovery = {
  id: "mattrax-server",
  matches: (clientId) => isServerOrigin(clientId),
  resolve: (_context, clientId, existing) => {
    if (!isServerOrigin(clientId)) return null;
    return {
      clientId,
      clientDiscoveryId: "mattrax-server",
      name: clientId === "https://manage.mattrax.app" ? "Mattrax Cloud" : "Mattrax server",
      uri: clientId,
      redirectUris: [`${clientId}/auth/sso/callback`],
      scopes: SERVER_SCOPES,
      tokenEndpointAuthMethod: "none",
      grantTypes: ["authorization_code", "refresh_token"],
      responseTypes: ["code"],
      type: "web",
      disabled: false,
      createdAt: existing?.createdAt,
      updatedAt: existing?.updatedAt,
    };
  },
};

