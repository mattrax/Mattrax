/**
 * Memoise a decoder by query version rather than input identity.
 *
 * TanStack's Solid adapter exposes query data as a reconciled projection
 * store: a refetch or `setQueryData` mutates the existing root and nested
 * proxies in place, so their identity never changes. Keying a cache on identity
 * therefore freezes the first decode forever. The query's `dataUpdateCount`
 * (or `dataUpdatedAt`) is the reliable invalidation signal; reading it on each
 * call also registers it as a reactive dependency, so a memo that calls the
 * decoder recomputes when a new response lands.
 */
import { hashKey } from "@tanstack/solid-query";
import type { QueryClient, QueryKey } from "@tanstack/solid-query";
import { createSignal, onCleanup } from "solid-js";

/**
 * A monotonically increasing counter for one query's data updates.
 *
 * The Solid adapter does not expose `dataUpdateCount` on the hook result, and
 * `dataUpdatedAt` is millisecond-granular. Subscribing to the query cache gives
 * the same invalidation signal without either gap: `setQueryData` and every
 * fetch land as a new count.
 */
export function createQueryVersion(queryClient: QueryClient, queryKey: QueryKey): () => number {
  const [version, setVersion] = createSignal(0);
  const hash = hashKey(queryKey);
  let last = queryClient.getQueryState(queryKey)?.dataUpdateCount ?? 0;

  onCleanup(
    queryClient.getQueryCache().subscribe((event) => {
      if (event.query.queryHash !== hash) return;

      const count = event.query.state.dataUpdateCount;

      if (count === last) return;
      last = count;
      setVersion((value) => value + 1);
    }),
  );

  return version;
}

export function memoizeByVersion<Input, Output>(
  version: () => number,
  decode: (input: Input) => Output,
): (input: Input) => Output {
  let seen = false;
  let lastVersion: number;
  let lastInput: Input;
  let lastOutput: Output;

  return (input) => {
    const currentVersion = version();

    if (!seen || currentVersion !== lastVersion || input !== lastInput) {
      seen = true;
      lastVersion = currentVersion;
      lastInput = input;
      lastOutput = decode(input);
    }

    return lastOutput;
  };
}
