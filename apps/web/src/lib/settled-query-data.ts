/**
 * Read secondary query data only after success so first loads keep local
 * fallbacks instead of briefly treating stale/pending data as settled.
 */
export function settledQueryData<T>(query: {
  readonly isSuccess: boolean;
  readonly data: T | undefined;
}): T | undefined {
  return query.isSuccess ? query.data : undefined;
}
