import { getRequestEvent, isServer } from "@solidjs/web";

/**
 * Deployment-wide, non-secret flags for the current document.
 *
 * The value is a runtime binding on both hosts: a Worker binding on Cloudflare
 * and `process.env` in the self-hosted Node server. The middleware stores it on
 * the request so the server render can decide what to draw before hydration,
 * and the document injects the same value as `window.__MATTRAX_CLOUD__` so the
 * first client render agrees without a fetch or a layout flash.
 */
export type DeploymentBrowserConfig = {
  readonly cloud: boolean;
};

const configs = new WeakMap<Request, DeploymentBrowserConfig>();

export const setDeploymentConfig = (request: Request, config: DeploymentBrowserConfig): void => {
  configs.set(request, config);
};

export const getDeploymentConfig = (request: Request): DeploymentBrowserConfig | undefined =>
  configs.get(request);

/** True when this process is the hosted product, false for self-hosted. */
export const isCloudDeployment = (): boolean => {
  if (isServer) {
    const request = getRequestEvent()?.request;

    return request ? (getDeploymentConfig(request)?.cloud ?? false) : false;
  }

  return typeof window !== "undefined" && window.__MATTRAX_CLOUD__ === true;
};
