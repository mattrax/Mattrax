import * as HttpGroups from "./Http/index.js";
import { normalisePath, pathSegments, shouldExposeMcpPath } from "./paths.js";

export type McpToolEndpoint = {
  readonly path: string;
  readonly method: string;
};

/** Endpoint table keyed by the API method identifier. */
export type McpToolEndpoints = Readonly<Record<string, McpToolEndpoint>>;

type ApiGroupLike = {
  readonly identifier: string;
  readonly endpoints: Readonly<Record<string, McpToolEndpoint>>;
};

/**
 * Every endpoint the MCP gateway can turn into a tool.
 *
 * This is deliberately a single object: the gateway builds tools from it, the
 * API context advertises its method identifiers, and the OAuth route policy is
 * derived from the same value. A group that is not merged here has no tool, and
 * the trusted authorization boundary rejects it for MCP credentials.
 */
const toolEndpoints = {
  ...HttpGroups.enterpriseAccountApi.endpoints,
  ...HttpGroups.enterpriseApi.endpoints,
  // The application endpoints moved out of the main group to keep its
  // generated declaration small; keep them in the same tool surface.
  ...HttpGroups.enterpriseApplicationApi.endpoints,
  // Gated destructive endpoints live on the approval group; the approval queue
  // and policy administration themselves stay human-only (blocked below).
  ...HttpGroups.enterpriseApprovalApi.endpoints,
  ...HttpGroups.enterpriseAttributeApi.endpoints,
  // Device search and saved views. Search was moved here to keep the main
  // group under the declaration-size limit; MCP still exposes it.
  ...HttpGroups.enterpriseDeviceViewApi.endpoints,
} satisfies McpToolEndpoints;

/** The merged catalogue routes, without emitting the huge endpoint map in .d.ts. */
export const mcpToolEndpointRoutes = (): ReadonlyArray<McpToolEndpoint> =>
  Object.values(toolEndpoints).map(({ path, method }) => ({ path, method }));

/** API group identifiers merged into the catalogue above. */
const CATALOGUE_GROUPS = new Set([
  "EnterpriseAccount",
  "EnterpriseApi",
  "EnterpriseApplication",
  "EnterpriseApproval",
  "EnterpriseAttribute",
  "EnterpriseDeviceView",
]);

const isApiGroup = (value: unknown): value is ApiGroupLike =>
  (typeof value === "function" || typeof value === "object") &&
  value !== null &&
  "identifier" in value &&
  typeof (value as { readonly identifier: unknown }).identifier === "string" &&
  "endpoints" in value;

// SAFETY: the module namespace mixes API groups with schemas and clients; the
// predicate narrows by the group's runtime shape immediately below.
const apiGroups = (Object.values(HttpGroups) as ReadonlyArray<unknown>).filter(isApiGroup);

/** The tool surface after the exposure policy removes administrator routes. */
export const MCP_EXPOSED_TOOL_ENDPOINTS: McpToolEndpoints = Object.fromEntries(
  Object.entries(toolEndpoints).filter(([, endpoint]) => shouldExposeMcpPath(endpoint.path)),
);

/**
 * Routes the gateway itself calls with the delegated bearer and that are not
 * generated tools: its context bootstrap, and the public OpenAPI document used
 * by the get_openapi tool.
 */
export const MCP_GATEWAY_ALLOWED_PATHS: ReadonlySet<string> = new Set([
  "/api/v1/mcp/context",
  "/api/openapi.json",
]);

const exposedTemplates = Object.values(MCP_EXPOSED_TOOL_ENDPOINTS).map((endpoint) =>
  pathSegments(endpoint.path),
);

/**
 * Routes that are not tools: every endpoint from a group the catalogue does not
 * merge, plus the catalogue endpoints the exposure policy hides.
 */
const restrictedTemplates = apiGroups.flatMap((group) =>
  Object.values(group.endpoints)
    .filter((endpoint) =>
      CATALOGUE_GROUPS.has(group.identifier) ? !shouldExposeMcpPath(endpoint.path) : true,
    )
    .map((endpoint) => pathSegments(endpoint.path)),
);

/**
 * Match a concrete request path against the catalogue route templates.
 *
 * Parameters are positional wildcards, so an identifier that happens to read
 * like a blocked word (a tenant called "webhooks") stays a parameter instead of
 * becoming path structure. A template is the only thing that can be allowed, so
 * any route the catalogue never merges fails closed.
 */
const matchesTemplate = (template: readonly string[], segments: readonly string[]) =>
  template.length === segments.length &&
  template.every((part, index) => part.startsWith(":") || part === segments[index]);

/** Static segments are more specific than parameters, left to right. */
const specificity = (template: readonly string[]) =>
  template.map((part) => (part.startsWith(":") ? 0 : 1));

const compareSpecificity = (left: readonly number[], right: readonly number[]) => {
  for (let index = 0; index < left.length; index++)
    if (left[index] !== right[index]) return left[index]! - right[index]!;

  return 0;
};

/** Specificity of the most specific template matching the path, if any. */
const bestMatch = (templates: ReadonlyArray<readonly string[]>, segments: readonly string[]) => {
  let best: ReadonlyArray<number> | undefined;

  for (const template of templates) {
    if (!matchesTemplate(template, segments)) continue;

    const candidate = specificity(template);

    if (best === undefined || compareSpecificity(candidate, best) > 0) best = candidate;
  }

  return best;
};

/**
 * Whether a delegated MCP credential may call a route directly.
 *
 * The gateway hides administrator routes from its tool catalogue, but the same
 * OAuth bearer is accepted by the REST API. The catalogue is a positive
 * allow-list, and a route that resolves to a more specific non-tool template
 * (a literal route that would shadow a parameter) is denied too.
 */
export const isMcpCredentialRouteAllowed = (path: string) => {
  const normalised = normalisePath(path);

  if (MCP_GATEWAY_ALLOWED_PATHS.has(normalised)) return true;

  const segments = normalised.split("/").filter((segment) => segment.length > 0);
  const exposed = bestMatch(exposedTemplates, segments);

  if (exposed === undefined) return false;

  const restricted = bestMatch(restrictedTemplates, segments);

  // A tie is ambiguous: the router may dispatch the non-tool handler, so deny.
  return restricted === undefined || compareSpecificity(exposed, restricted) > 0;
};
