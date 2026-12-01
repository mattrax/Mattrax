export { DEPLOYMENT_HEADER, DEPLOYMENT_META_NAME } from "./deployment-meta";

/**
 * The id of the build currently serving this process. The Vite config replaces
 * `__MATTRAX_BUILD_ID__` at build time; the fallback keeps unit tests and
 * bare-bones tooling working when they import a module that pulls this in.
 */
export const DEPLOYMENT_ID =
  typeof __MATTRAX_BUILD_ID__ === "undefined" ? "development" : __MATTRAX_BUILD_ID__;

/**
 * The release version of the server bundle. The release workflow stamps the
 * git tag into the Docker build and the Vite config replaces
 * `__MATTRAX_VERSION__`; a source build reports the package version.
 */
export const SERVER_VERSION =
  typeof __MATTRAX_VERSION__ === "undefined"
    ? "0.0.0"
    : __MATTRAX_VERSION__.trim().replace(/^v/i, "") || "0.0.0";
