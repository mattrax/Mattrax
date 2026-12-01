import { useLocation, useParams } from "@solidjs/router";
import { Option, Schema } from "effect";
import { TenantRouteParams } from "./routes";

/**
 * The tenant segment of the current URL, read from the committed location.
 *
 * `useParams()` is derived from the router's async match graph, so during
 * hydration or a pending navigation a read can be a pending async value. A
 * query key, an observer or a page that touches it from an untracked scope
 * would then suspend (or trip the strict-read diagnostic). The pathname is the
 * committed URL and is always a string, which is all a tenant key needs —
 * `resolveTenantId` turns the segment into the API's id either way.
 */
export const useTenantParam = (): (() => string | undefined) => {
  const location = useLocation();

  return () => {
    const raw = /^\/t\/([^/]+)/.exec(location.pathname)?.[1];

    if (raw === undefined) return undefined;

    try {
      return decodeURIComponent(raw);
    } catch {
      return raw;
    }
  };
};

/**
 * Typed reader for the file-based router. `useParams()` is an untyped record;
 * decoding it here keeps a missing or malformed segment from reaching a page as
 * a truthy string. Returns `Partial` because a route can be rendered before the
 * router resolves its parameters.
 */
export const useTenantRouteParams = (): Partial<TenantRouteParams> =>
  Option.getOrUndefined(Schema.decodeUnknownOption(TenantRouteParams)(useParams())) ?? {};
