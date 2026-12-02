import type { EndpointPromise } from "./transport";
import { queryOptions } from "@tanstack/solid-query";
import type { QueryClient, QueryFunctionContext } from "@tanstack/solid-query";
import { isServer } from "@solidjs/web";

type EndpointData<T> = T extends EndpointPromise<infer A, unknown> ? A : never;

type EndpointError<T> = T extends EndpointPromise<unknown, infer E> ? E : never;

export const enterpriseQueryOptions = <
  A,
  E,
  T extends EndpointPromise<A, E>,
  TQueryKey extends readonly unknown[],
>(options: {
  queryKey: TQueryKey;
  queryFn: (context: QueryFunctionContext<TQueryKey>) => T;
  /** Best-effort cache hydration from a successful endpoint response. */
  onData?: (data: EndpointData<T>, client: QueryClient) => void;
  enabled?: boolean;
  /** Leave endpoint failures in state instead of throwing to the error boundary. */
  throwOnError?: boolean;
  suspense?: boolean;
  /** Override the cache's stale window for a query that must reflect a just-made change. */
  staleTime?: number;
  refetchOnMount?: boolean | "always";
  /** Drop a cache entry as soon as nothing observes it (per-identity data). */
  gcTime?: number;
}) =>
  queryOptions<EndpointData<T>, EndpointError<T>, EndpointData<T>, TQueryKey>({
    queryKey: options.queryKey,
    queryFn: async (context) => {
      // SAFETY: awaiting the endpoint promise removes its phantom error field;
      // its resolved value is exactly `EndpointData<T>`.
      const data = (await options.queryFn(context)) as EndpointData<T>;
      options.onData?.(data, context.client);

      return data;
    },
    throwOnError: options.throwOnError,
    ...(options.suspense === undefined ? {} : { suspense: options.suspense }),
    // Leave unset options out entirely: an explicit `undefined` would override
    // the QueryClient's 30-second stale window and refetch every warmed key.
    ...(options.staleTime === undefined ? {} : { staleTime: options.staleTime }),
    ...(options.refetchOnMount === undefined
      ? {}
      : { refetchOnMount: options.refetchOnMount }),
    ...(options.gcTime === undefined ? {} : { gcTime: options.gcTime }),
    // The API Worker authenticates with the browser's cookie; a server render
    // has no reliable way to forward it through every endpoint. Keep all
    // endpoint queries idle during SSR and let hydration fetch them.
    enabled: !isServer && (options.enabled ?? true),
  });
