/**
 * Normalise a path the way the Effect router matches it before applying a
 * security rule: decode escapes, drop matrix parameters, collapse duplicate
 * slashes, strip a trailing slash and fold case.
 *
 * Shared by the credential rate limiter and the sign-in observer so
 * `/API/V1//completePasskeySignIn/` cannot bypass either while still reaching
 * the handler.
 */
export const normalisePath = (pathname: string): string => {
  let decoded = pathname;

  try {
    decoded = decodeURIComponent(pathname);
  } catch {
    // A malformed escape cannot match a route; leave it as-is.
  }

  return (
    decoded
      .replaceAll(/;.*?(?=\/|$)/g, "")
      .replaceAll(/\/+/g, "/")
      .replace(/\/$/, "")
      .toLowerCase() || "/"
  );
};

/** Split a REST path into whole, non-empty segments (ignoring any query string). */
const pathSegments = (path: string) =>
  (path.split("?")[0] ?? "").split("/").filter((segment) => segment.length > 0);

const hasPathSegment = (path: string, segment: string) => pathSegments(path).includes(segment);

const hasAdjacentPathSegments = (path: string, first: string, second: string) => {
  const segments = pathSegments(path);

  return segments.some((segment, index) => segment === first && segments[index + 1] === second);
};

/**
 * Whether the MCP tool catalogue may expose a REST route.
 *
 * Account paths are matched as substrings; sensitive device and recovery
 * endpoints use whole segments so a longer path or a trailing slash cannot
 * slip through. The trusted API boundary also consults this for OAuth
 * credentials, so hiding a tool is not the only thing that protects the route.
 */
export const shouldExposeMcpPath = (path: string) => {
  if (path.includes("/account")) return false;

  if (path.includes("/mcp/")) return false;

  // Account deletion (and its preview) is personal lifecycle, never an MCP tool.
  if (path.endsWith("/v1/me") || path.includes("/v1/me/") || path.endsWith("/v1/deleteMe"))
    return false;

  if (path.includes("email-change") || path.includes("email-verification")) return false;

  if (path.includes("/answers")) return false;

  // Per-device secret reads are privileged, step-up and audited operations.
  // They are never part of the consent grant an MCP client receives, and a
  // model must not be able to retrieve a recovery key or bypass code.
  for (const blocked of ["recovery-key", "local-admin", "activation-lock-bypass-code"])
    if (hasPathSegment(path, blocked)) return false;

  // Approving an account recovery is an account-security decision, not a
  // delegated fleet operation.
  if (hasAdjacentPathSegments(path, "recovery", "approve")) return false;

  // Credentials, secret material and administrator management are not part of
  // the consent grant an MCP client receives, even when the signed-in account
  // happens to hold the underlying permission.
  for (const blocked of [
    "/scim-tokens",
    "/webhooks",
    "/roles",
    "/invitations",
    "/accounts",
    "/members",
    "/abm",
    "/vpp",
    "/api-tokens",
    "/backups",
    // Approving and editing four-eyes policies is never delegated to an MCP
    // client, even one that holds approvals.write.
    "/approvals",
    "/approval-policies",
    // Handover archives contain every escrowed device secret and are not part
    // of the consent grant an MCP client receives. The token-bearing download
    // in particular must never be reachable through a generated tool.
    "/devices/handover",
  ])
    if (path.includes(blocked)) return false;

  return true;
};

/** The gateway's own bootstrap route, which is not a generated tool. */
export const MCP_GATEWAY_CONTEXT_PATH = "/api/v1/mcp/context";

/**
 * Whether a delegated MCP credential may call a route directly.
 *
 * The gateway needs its context endpoint with the same bearer it forwards to
 * tools; everything else follows the exposure policy exactly.
 */
export const isMcpCredentialRouteAllowed = (path: string) =>
  shouldExposeMcpPath(path) || normalisePath(path) === MCP_GATEWAY_CONTEXT_PATH;
