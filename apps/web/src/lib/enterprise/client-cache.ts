/**
 * A weak cache for expensive API clients.
 *
 * `HttpApiClient.make` reflects over every endpoint and builds a codec for
 * each one, so doing it per request blocks the main thread before the browser
 * even starts fetching. Clients are cached per transport recipe and base URL,
 * never per headers: headers are applied per call by the transport wrapper, so
 * a cached client cannot carry another request's cookies.
 */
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

    return client;
  };
};
