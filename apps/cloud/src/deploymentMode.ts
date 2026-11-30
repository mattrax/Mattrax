/**
 * The deployment-mode flag shared by the Cloud/self-hosted composition.
 *
 * `CF_VERSION_METADATA` exists on Cloudflare Workers and on the container image
 * (the Worker runtime is embedded there), so it cannot distinguish hosted from
 * self-hosted. `MATTRAX_CLOUD` is the explicit product switch.
 */
export const parseDeploymentFlag = (value: string | undefined): boolean =>
  /^(1|true|yes|on)$/i.test(value?.trim() ?? "");

export const isHostedDeployment = (env: { readonly MATTRAX_CLOUD?: string }): boolean =>
  parseDeploymentFlag(env.MATTRAX_CLOUD);
