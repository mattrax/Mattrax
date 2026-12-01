import { Option, Schema } from "effect";
import { enterpriseSecurityHeaders } from "~/lib/enterprise-headers";

/**
 * The self-hosted deployment update status returned by
 * `GET /api/deployment/update` and refreshed by `POST …/check`.
 *
 * `latest` is null when the deployment could not reach the release manifest
 * (offline, air-gapped or GitHub unavailable). That is a soft state: it must
 * read as "could not check", never as an application error.
 */
export const DeploymentUpdate = Schema.Struct({
  current: Schema.String,
  latest: Schema.NullOr(Schema.String),
  updateAvailable: Schema.NullOr(Schema.Boolean),
  checkedAt: Schema.NullOr(Schema.String),
  stale: Schema.Boolean,
  notesUrl: Schema.NullOr(Schema.String),
  releasedAt: Schema.NullOr(Schema.String),
  image: Schema.NullOr(Schema.String),
});

export type DeploymentUpdate = typeof DeploymentUpdate.Type;

export const loadDeploymentUpdate = async (
  tenantId: string,
  force: boolean,
): Promise<DeploymentUpdate> => {
  const path = force ? "/api/deployment/update/check" : "/api/deployment/update";
  const method = force ? "POST" : "GET";
  const response = await fetch(`${path}?tenantId=${encodeURIComponent(tenantId)}`, {
    method,
    headers: {
      accept: "application/json",
      ...enterpriseSecurityHeaders(method),
    },
  });

  if (!response.ok) throw new Error(`The update check is unavailable (${response.status}).`);

  const decoded = Option.getOrUndefined(
    Schema.decodeUnknownOption(DeploymentUpdate)(await response.json()),
  );

  if (!decoded) throw new Error("The update check returned an unexpected shape");

  return decoded;
};

export type DeploymentUpdateState = {
  readonly label: string;
  readonly tone: "muted" | "current" | "update" | "error";
};

/** The single human-readable state for the About page's live region. */
export const describeDeploymentUpdate = (
  result: DeploymentUpdate | undefined,
  options: { readonly pending: boolean; readonly failed: boolean },
): DeploymentUpdateState => {
  if (options.pending) return { label: "Checking for updates…", tone: "muted" };

  if (!result)
    return options.failed
      ? { label: "Could not check for updates.", tone: "error" }
      : { label: "Checking for updates…", tone: "muted" };

  if (result.latest === null) return { label: "Could not check for updates.", tone: "error" };

  if (result.updateAvailable === true)
    return {
      label: `Update available: ${result.latest}${result.stale ? " (last known)" : ""}`,
      tone: "update",
    };

  if (result.updateAvailable === false)
    return {
      label: `This deployment is up to date.${result.stale ? " (last known)" : ""}`,
      tone: "current",
    };

  return {
    label: `Could not compare versions.${result.stale ? " (last known)" : ""}`,
    tone: "error",
  };
};

export const deploymentUpdateToneClass = (tone: DeploymentUpdateState["tone"]): string => {
  switch (tone) {
    case "current":
      return "text-success";
    case "update":
      return "text-foreground";
    case "error":
      return "text-muted-foreground";
    case "muted":
      return "text-muted-foreground";
  }
};
