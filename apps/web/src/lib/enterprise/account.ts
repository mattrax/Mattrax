import type { RouteParam, EnterpriseRequestContext, EnterpriseDownloadOptions } from "./transport";
import { required, endpoint, accountEndpoint, adminEndpoint, download } from "./transport";
import type { AdminAccountsQuery, UpdateMeRequest } from "@mattrax/enterprise-domain/client";
import type { StepUpAction } from "~/lib/step-up-bus";
import type { AuditSearchQuery } from "@mattrax/enterprise-domain/client";

/** Account profile, administrator directory, sessions and the step-up ceremony. */
export const createAccountClient = () => ({
  request: (
    path: string,
    options: Omit<EnterpriseDownloadOptions, "stepUp" | "approvalAction"> = {},
  ) => download(path, { ...options, stepUp: false }),
  me: () => accountEndpoint((api) => api.me({})),
  /** Whether this account can be deleted, and the tenant the cascade would remove. */
  getAccountDeletion: () => accountEndpoint((api) => api.getAccountDeletion({})),
  /**
   * Delete the account and the solo tenant it owns. The server re-checks the
   * typed address and the ownership/membership rules, so the result is not
   * trusted from the preview alone.
   */
  deleteAccount: (payload: { confirmEmail: string }, context: EnterpriseRequestContext = {}) =>
    accountEndpoint((api) => api.deleteMe({ payload }), { ...context }),
  /** Account-level profile fields, including the default landing tenant. */
  updateMe: (payload: UpdateMeRequest, context: EnterpriseRequestContext = {}) =>
    accountEndpoint((api) => api.updateMe({ payload }), { ...context }),
  /** Platform operator catalogue; the API rejects non-superadmins. */
  listAdminAccounts: (query: AdminAccountsQuery = {}) =>
    adminEndpoint((api) => api.listAdminAccounts({ query })),
  patchAdminAccountSuperadmin: (accountId: RouteParam, superadmin: boolean) =>
    adminEndpoint((api) =>
      api.patchAdminAccountSuperadmin({
        params: { accountId: required(accountId, "accountId") },
        payload: { superadmin },
      }),
    ),
  listMcpConnections: () => accountEndpoint((api) => api.listMcpConnections({})),
  revokeMcpConnection: (connectionId: RouteParam) =>
    accountEndpoint((api) =>
      api.revokeMcpConnection({
        params: { connectionId: required(connectionId, "connectionId") },
      }),
    ),
  approveAccountRecovery: (tenantId: RouteParam, token: string) =>
    endpoint(
      (api) =>
        api.approveAccountRecovery({
          params: { tenantId: required(tenantId, "tenantId") },
          payload: { token },
        }),
      { stepUp: "recovery-approve" },
    ),
  cancelEmailChange: (token: string) =>
    accountEndpoint((api) => api.cancelEmailChange({ payload: { token } })),
  requestAccountRecovery: (email: string) =>
    accountEndpoint((api) => api.requestAccountRecovery({ payload: { email } })),
  verifyAccountRecovery: (token: string) =>
    accountEndpoint((api) => api.verifyAccountRecovery({ payload: { token } })),
  listAccountSessions: () => accountEndpoint((api) => api.listAccountSessions()),
  revokeAccountSession: (sessionId: RouteParam) =>
    accountEndpoint((api) =>
      api.revokeAccountSession({ params: { sessionId: required(sessionId, "sessionId") } }),
    ),
  revokeAllAccountSessions: () =>
    accountEndpoint((api) => api.revokeAllAccountSessions(), { stepUp: "sessions-revoke-all" }),
  listLoginAttempts: () => accountEndpoint((api) => api.listLoginAttempts()),
  searchAccountAuditLog: (query: AuditSearchQuery = {}) =>
    accountEndpoint((api) => api.searchAccountAuditLog({ query })),
  exportAccountAuditLog: (query: AuditSearchQuery = {}) =>
    accountEndpoint((api) => api.exportAccountAuditLog({ query })),
  stepUpMethods: () => accountEndpoint((api) => api.stepUpMethods({})),
  stepUpTotp: (payload: { code: string; action: StepUpAction }) =>
    accountEndpoint((api) => api.stepUpTotp({ payload })),
  beginStepUpPasskey: (payload: { action: StepUpAction }) =>
    accountEndpoint((api) => api.beginStepUpPasskey({ payload })),
  completeStepUpPasskey: (payload: { stepUpToken: string; response: string }) =>
    accountEndpoint((api) => api.completeStepUpPasskey({ payload })),
});
