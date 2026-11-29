import { isServer } from "@solidjs/web";
import { queryOptions } from "@tanstack/solid-query";
import { authClient } from "~/lib/auth";

/** The account's API tokens are an auth-service read, not a tenant endpoint. */
export const accountApiTokensKey = ["enterprise", "account-api-tokens"] as const;

export const accountApiTokensQueryOptions = () =>
  queryOptions({
    queryKey: accountApiTokensKey,
    queryFn: () => authClient.listApiTokens(),
    enabled: !isServer,
  });
