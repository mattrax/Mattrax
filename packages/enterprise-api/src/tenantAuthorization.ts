import { Cause, Effect, Exit, Option } from "effect";
import type { HeaderRecord } from "@mattrax/enterprise-domain";
import type { EnterpriseDb } from "@mattrax/enterprise-core";
import { hasMfaFactor } from "@mattrax/enterprise-core";
import {
  EnterpriseAuth,
  EnterpriseForbidden,
  credentialPermissions,
  hasPermission,
  hasUnrestrictedCredential,
} from "@mattrax/enterprise-domain";
import type { Permission } from "@mattrax/enterprise-domain";
import { loadTenantAccess } from "@mattrax/enterprise-identity";
import { parseStoredCredentialScopes } from "@mattrax/enterprise-backend";
import { catchCausePreservingInterrupts } from "./errorBoundary.js";

/**
 * One tenant permission check for raw routes that are not part of an
 * `HttpApiGroup`.
 *
 * The typed API gets this from `requireTenant`; raw routes (realtime, the
 * self-hosted deployment status endpoints) use this helper so the same
 * verification, credential ceiling, tenant MFA gate and 404-not-probeable
 * membership rule apply everywhere.
 */
export type TenantPermissionAuthorization =
  | {
      readonly allowed: true;
      readonly accountId: string;
      /** The account revision the credential was verified against. */
      readonly authRevision: string;
      readonly sessionId: string | null;
      readonly credential: "session" | "api-token" | "oauth";
    }
  | {
      readonly allowed: false;
      readonly status: 401 | 403 | 404;
      readonly message: string;
    };

export const authorizeTenantPermission = (input: {
  readonly db: EnterpriseDb;
  readonly auth: EnterpriseAuth["Service"];
  readonly tenantId: string;
  /**
   * The real Request, so cookie-authentication CSRF policy sees the method and
   * URL. Header-only callers are for safe (GET) routes such as realtime.
   */
  readonly request: Request | { readonly headers: HeaderRecord };
  readonly permission: Permission;
  /** Human-readable action for the denial message, e.g. "view updates". */
  readonly action: string;
}): Effect.Effect<TenantPermissionAuthorization, never> =>
  Effect.gen(function* () {
    const resolved = yield* Effect.exit(input.auth.requireUser(input.request));

    if (Exit.isFailure(resolved)) {
      const failure = Cause.findErrorOption(resolved.cause);

      return {
        allowed: false,
        status: Option.isSome(failure) && failure.value instanceof EnterpriseForbidden ? 403 : 401,
        message: `Sign in to ${input.action}.`,
      } as const;
    }

    const { user, apiToken, oauth } = resolved.value;

    const credential: "session" | "api-token" | "oauth" = apiToken
      ? "api-token"
      : oauth
        ? "oauth"
        : "session";

    if (!user.emailVerified)
      return {
        allowed: false,
        status: 403,
        message: `Verify your email address before you can ${input.action}.`,
      } as const;

    // A tenant-bound credential cannot reach another tenant. Report it as
    // missing so a token holder cannot probe tenant existence.
    if (apiToken?.tenantId && apiToken.tenantId !== input.tenantId)
      return { allowed: false, status: 404, message: "Tenant not found" } as const;

    const tenantAccess = yield* loadTenantAccess(input.db, user.id, input.tenantId);

    if (!tenantAccess) return { allowed: false, status: 404, message: "Tenant not found" } as const;

    if (tenantAccess.organization.requireMfa && !hasMfaFactor(user))
      return {
        allowed: false,
        status: 403,
        message:
          "This tenant requires multi-factor authentication. Add a passkey or authenticator app to your account first.",
      } as const;

    const credentialScopes = apiToken
      ? parseStoredCredentialScopes(apiToken.scopes)
      : oauth
        ? Array.from(oauth.scopes ?? [])
        : null;

    if (
      credentialScopes !== null &&
      !hasUnrestrictedCredential(credentialScopes) &&
      !credentialPermissions(credentialScopes).has(input.permission)
    )
      return {
        allowed: false,
        status: 403,
        message: `This credential does not include the ${input.permission} permission.`,
      } as const;

    if (!hasPermission(tenantAccess.role.permissions, input.permission))
      return {
        allowed: false,
        status: 403,
        message: `Your role does not include the ${input.permission} permission.`,
      } as const;

    return {
      allowed: true,
      accountId: user.id,
      authRevision: user.authRevision,
      sessionId: resolved.value.session?.sessionId ?? null,
      credential,
    } as const;
  }).pipe(
    // An auth service failure (expired session, revoked token, disabled
    // account) must stay a clean 401 rather than an unhandled defect.
    catchCausePreservingInterrupts(() =>
      Effect.succeed({
        allowed: false,
        status: 401,
        message: `Sign in to ${input.action}.`,
      } as const),
    ),
  );
