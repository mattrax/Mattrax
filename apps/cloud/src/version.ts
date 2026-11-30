import { version as packageVersion } from "../package.json" with { type: "json" };

/**
 * The version this build reports.
 *
 * Release images are built with `MATTRAX_VERSION` set to the git tag, and the
 * container keeps it in the environment so an operator can also inspect it.
 * Vite replaces `__MATTRAX_VERSION__` at build time for hosts whose runtime
 * environment is not available to the bundle. A local build has neither and
 * falls back to the workspace package version (`0.0.0`).
 */
declare const __MATTRAX_VERSION__: string | undefined;

const buildVersion = typeof __MATTRAX_VERSION__ === "string" ? __MATTRAX_VERSION__.trim() : "";

/**
 * Node hosts can also change the release version at runtime without rebuilding.
 * Workers get the binding through the env schema instead; `process` is absent
 * where it is not defined.
 */
const runtimeVersion =
  typeof process === "undefined" ? "" : (process.env.MATTRAX_VERSION?.trim() ?? "");

/** Strip the release tag's leading `v` so every surface displays 1.4.0. */
const normalise = (value: string): string => value.replace(/^v/i, "").trim();

/**
 * Resolve the server version, preferring the deployment's runtime binding over
 * the build-time stamp and finally the package version.
 */
export const serverVersion = (configured?: string): string =>
  normalise(configured?.trim() || runtimeVersion || buildVersion || packageVersion);
