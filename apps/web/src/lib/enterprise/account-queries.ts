import { enterpriseKeys } from "./keys";
import { enterpriseQueryOptions } from "./query-options";
import { infiniteQueryOptions } from "@tanstack/solid-query";
import type { InfiniteData } from "@tanstack/solid-query";
import type { AdminAccountsQuery } from "@mattrax/enterprise-domain/client";
import { isServer } from "@solidjs/web";
import type { AccountAuditSearchResponse, AuditSearchQuery } from "@mattrax/enterprise-domain/client";

import type { Enterprise } from "./clients";
import { buildMeQueryOptions } from "~/lib/me-options";

/** Account profile, administrator directory, sessions and the step-up ceremony. */
export const createAccountQueries = (api: Enterprise) => {
  const meQueryOptions = (userId?: string, enabled = true) =>
    buildMeQueryOptions({ userId, enabled, fetchMe: () => api.me() });
  return {
  me: (userId?: string) => meQueryOptions(userId),
  accountDeletion: () =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.accountDeletion(),
      queryFn: () => api.getAccountDeletion(),
    }),
  adminAccounts: (query: AdminAccountsQuery = {}) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.adminAccounts(query),
      queryFn: () => api.listAdminAccounts(query),
    }),
  mcpConnections: () =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.mcpConnections(),
      queryFn: () => api.listMcpConnections(),
      enabled: !isServer,
    }),
  accountActivity: (query: AuditSearchQuery = {}) =>
    infiniteQueryOptions<
      AccountAuditSearchResponse,
      Error,
      InfiniteData<AccountAuditSearchResponse>,
      readonly unknown[],
      string | undefined
    >({
      queryKey: enterpriseKeys.accountActivity(query),
      queryFn: ({ pageParam }) => api.searchAccountAuditLog({ ...query, cursor: pageParam }),
      initialPageParam: undefined,
      getNextPageParam: (lastPage) => lastPage.nextCursor ?? undefined,
      enabled: !isServer,
    }),
  loginAttempts: (accountId: string | undefined) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.loginAttempts(accountId),
      queryFn: () => api.listLoginAttempts(),
      enabled: Boolean(accountId) && !isServer,
    }),
  accountSessions: () =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.accountSessions(),
      queryFn: () => api.listAccountSessions(),
      enabled: !isServer,
    }),
  };
};
