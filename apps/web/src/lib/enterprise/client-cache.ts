/**
 * A weak cache for expensive API clients.
 *
 * `HttpApiClient.make` reflects over every endpoint and builds a codec for
 * each one, so doing it per request blocks the main thread before the browser
 * even starts fetching. Clients are cached per transport recipe and base URL,
 * never per headers: headers are applied per call by the transport wrapper, so
 * a cached client cannot carry another request's cookies.
 */
const buildsByScope = new WeakMap<WeakKey, number>();

/**
 * Test diagnostic: how many clients a cache built for a transport scope.
 * Production never reads this; it lets the reuse test prove the wiring without
 * replacing the module under test.
 */
export const clientCacheBuilds = (scope: WeakKey): number => buildsByScope.get(scope) ?? 0;

export const createClientCache = () => {
  const byScope = new WeakMap<WeakKey, Map<string, unknown>>();

  return <Client>(scope: WeakKey, key: string, build: () => Client): Client => {
    let byKey = byScope.get(scope);

    if (!byKey) {
      byKey = new Map();
      byScope.set(scope, byKey);
    }

    const cached = byKey.get(key);

    if (cached !== undefined) return cached as Client;

    const client = build();
    byKey.set(key, client);
    buildsByScope.set(scope, (buildsByScope.get(scope) ?? 0) + 1);

    return client;
  };
};
