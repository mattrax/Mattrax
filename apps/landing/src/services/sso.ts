import { Effect } from "effect";
import type { ClientDiscovery } from "@better-auth/oauth-provider";
import { isServerOrigin } from "./common";
import { LinkStore } from "./link-store";
import type { AppServices } from "./runtime";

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

const ORG_ROLES = new Set(["owner", "admin", "member"]);

export const orgsClaim = (user: { readonly id: string } | null | undefined, clientId: string) =>
  Effect.gen(function* () {
    if (!user || !isServerOrigin(clientId)) return [];
    const links = yield* LinkStore;
    const rows = yield* links.rolesForOrigin(user.id, clientId);
    const claims = new Set<string>();
    for (const row of rows) {
      for (const role of row.role.split(",")) {
        if (ORG_ROLES.has(role)) claims.add(`${row.organization_id}/${role}`);
      }
    }
    return [...claims].sort();
  }) satisfies Effect.Effect<string[], never, AppServices>;
