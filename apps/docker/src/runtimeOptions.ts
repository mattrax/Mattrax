import { directApns } from "./apns.js";
import { nodeWebhookAddressLookup } from "./webhookDns.js";

/**
 * The Node host caches one service graph for the process and delivers APNs
 * directly with each tenant's certificate. Keeping the selection here makes it
 * testable without booting the server or reading the environment.
 */
export const nodeApiRuntimeOptions = () => ({
  cacheHandler: true,
  apns: directApns(),
  // Self-host resolves webhook hostnames with the container's own resolver
  // instead of public DoH, so split-horizon and egress-restricted networks
  // behave the same way they do for every other outbound request.
  webhookAddressLookup: nodeWebhookAddressLookup(),
});
