import { describe, expect, it } from "vitest";
import * as Http from "./Http/index.js";
import {
  MCP_EXPOSED_TOOL_ENDPOINTS,
  MCP_GATEWAY_ALLOWED_PATHS,
  isMcpCredentialRouteAllowed,
  mcpToolEndpointRoutes,
} from "./mcpRoutes.js";
import { shouldExposeMcpPath } from "./paths.js";

type EndpointLike = {
  readonly path: string;
  readonly method: string;
};

type ApiGroupLike = {
  readonly identifier: string;
  readonly endpoints: Readonly<Record<string, EndpointLike>>;
};

/** API groups the gateway merges into its tool catalogue. */
const CATALOGUE_GROUPS = new Set([
  "EnterpriseAccount",
  "EnterpriseApi",
  "EnterpriseApplication",
  "EnterpriseApproval",
  "EnterpriseAttribute",
  "EnterpriseDeviceView",
]);

const groups = (): ReadonlyArray<ApiGroupLike> =>
  // SAFETY: the module namespace mixes API groups with schemas and clients; the
  // predicate narrows by the group's runtime shape.
  (Object.values(Http) as ReadonlyArray<unknown>).filter(
    (value): value is ApiGroupLike =>
      typeof value === "function" && "identifier" in value && "endpoints" in value,
  );

/** Turn a route template into a path a request could carry. */
const concretise = (path: string) => path.replaceAll(/:([A-Za-z][A-Za-z0-9]*)/g, "id");

describe("MCP credential route policy", () => {
  it("allows exactly the routes the catalogue can expose, plus its own routes", () => {
    for (const endpoint of mcpToolEndpointRoutes()) {
      const gateway = MCP_GATEWAY_ALLOWED_PATHS.has(endpoint.path);

      expect(isMcpCredentialRouteAllowed(concretise(endpoint.path)), endpoint.path).toBe(
        gateway || shouldExposeMcpPath(endpoint.path),
      );
    }

    for (const [identifier, endpoint] of Object.entries(MCP_EXPOSED_TOOL_ENDPOINTS)) {
      expect(shouldExposeMcpPath(endpoint.path), identifier).toBe(true);
      expect(isMcpCredentialRouteAllowed(concretise(endpoint.path)), identifier).toBe(true);
    }

    // The gateway calls these with the delegated bearer; they are not tools.
    for (const path of MCP_GATEWAY_ALLOWED_PATHS)
      expect(isMcpCredentialRouteAllowed(path)).toBe(true);

    expect(isMcpCredentialRouteAllowed("/API/V1/MCP/CONTEXT/")).toBe(true);
  });

  it("denies every endpoint outside the merged catalogue groups", () => {
    for (const group of groups()) {
      if (CATALOGUE_GROUPS.has(group.identifier)) continue;

      for (const endpoint of Object.values(group.endpoints))
        expect(
          isMcpCredentialRouteAllowed(concretise(endpoint.path)),
          `${group.identifier} ${endpoint.method} ${endpoint.path}`,
        ).toBe(false);
    }
  });

  it("denies secret and administrator routes the catalogue deliberately hides", () => {
    for (const path of [
      "/api/v1/tenants/t1/devices/d1/laps-password",
      "/api/v1/tenants/t1/devices/d1/bitlocker-keys/k1/reveal",
      "/api/v1/tenants/t1/devices/d1/recovery-key",
      "/api/v1/tenants/t1/devices/d1/local-admin",
      "/api/v1/tenants/t1/cutover/export",
      "/api/v1/tenants/t1/identity/directory/d1/sso-link",
      "/api/v1/tenants/t1/users/u1/merge",
      "/api/v1/tenants/t1/webhooks",
      "/api/v1/tenants/t1/backups",
      "/api/v1/tenants/t1/roles",
      "/api/v1/tenants/t1/approvals",
      "/api/v1/account/api-tokens",
      "/api/v1/me",
    ])
      expect(isMcpCredentialRouteAllowed(path), path).toBe(false);
  });

  it("matches parameters positionally instead of scanning for blocked words", () => {
    // A tenant or device id that reads like a blocked segment is still a value.
    expect(isMcpCredentialRouteAllowed("/api/v1/tenants/webhooks/devices/webhooks")).toBe(true);
    expect(isMcpCredentialRouteAllowed("/api/v1/tenants/t1/webhooks")).toBe(false);
  });
});
