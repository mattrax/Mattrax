import { directApns } from "./apns.js";

/**
 * The Node host caches one service graph for the process and delivers APNs
 * directly with each tenant's certificate. Keeping the selection here makes it
 * testable without booting the server or reading the environment.
 */
export const nodeApiRuntimeOptions = () => ({
  cacheHandler: true,
  apns: directApns(),
});
