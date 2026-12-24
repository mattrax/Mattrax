import { oauthProviderClient } from "@better-auth/oauth-provider/client";
import { passkeyClient } from "@better-auth/passkey/client";
import { stripeClient } from "@better-auth/stripe/client";
import { createAuthClient } from "better-auth/client";
import { deviceAuthorizationClient, emailOTPClient } from "better-auth/client/plugins";
import { createSignal } from "solid-js";
import { AUTH_PREFIX } from "./paths";

export const authClient = createAuthClient({
  baseURL: typeof window === "undefined" ? undefined : window.location.origin,
  basePath: AUTH_PREFIX,
  plugins: [
    emailOTPClient(),
    passkeyClient(),
    stripeClient({ subscription: true }),
    oauthProviderClient(),
    deviceAuthorizationClient(),
  ],
});

export type SessionState =
  | { readonly status: "loading" }
  | { readonly status: "signedOut" }
  | {
      readonly status: "signedIn";
      readonly user: { readonly id: string; readonly name: string; readonly email: string; readonly emailVerified: boolean };
      readonly sessionToken: string;
    };

const [sessionSignal, setSession] = createSignal<SessionState>({ status: "loading" });

/** The current Better Auth session. `loading` until the first check. */
export const session = sessionSignal;

/** Re-reads the session from the server. Call after sign-in or sign-out. */
export async function refreshSession(): Promise<SessionState> {
  const { data } = await authClient.getSession();
  const next: SessionState = data
    ? {
        status: "signedIn",
        user: data.user,
        sessionToken: data.session.token,
      }
    : { status: "signedOut" };
  setSession(() => next);
  return next;
}

export class AuthClientError extends Error {
  constructor(
    readonly code: string,
    message: string,
  ) {
    super(message);
  }
}

export function authError(failure: { readonly code?: string | undefined; readonly message?: string | undefined }): AuthClientError {
  return new AuthClientError(failure.code ?? "", failure.message ?? "");
}

export function errorText(cause: unknown, fallback = "Something went wrong. Try again."): string {
  if (cause && typeof cause === "object" && "message" in cause && typeof cause.message === "string" && cause.message) {
    return cause.message;
  }
  return fallback;
}
