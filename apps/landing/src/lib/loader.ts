import { createEffect, createSignal } from "solid-js";

export interface Loader<T> {
  readonly data: () => T | undefined;
  readonly error: () => Error | null;
  readonly loading: () => boolean;
  readonly reload: () => void;
}

/** Loads on mount and again whenever `key` changes. Stale responses are dropped. */
export function createLoader<T, K>(key: () => K, load: (key: K) => Promise<T>): Loader<T> {
  const [data, setData] = createSignal<T | undefined>(undefined);
  const [error, setError] = createSignal<Error | null>(null);
  const [loading, setLoading] = createSignal(true);
  const [revision, setRevision] = createSignal(0);
  let latest = 0;

  createEffect(
    () => ({ key: key(), revision: revision() }),
    ({ key: value }) => {
      const run = ++latest;
      setLoading(true);
      setError(null);
      load(value).then(
        (result) => {
          if (run !== latest) return;
          setData(() => result);
          setLoading(false);
        },
        (error_: unknown) => {
          if (run !== latest) return;
          setError(() => (error_ instanceof Error ? error_ : new Error("Something went wrong. Try again.")));
          setLoading(false);
        },
      );
    },
  );

  return {
    data,
    error,
    loading,
    reload: () => setRevision((value) => value + 1),
  };
}
