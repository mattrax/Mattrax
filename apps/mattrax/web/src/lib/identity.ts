import type { Identity, ProviderOption, Session } from "~/lib/api";

export function displayName(identity: Identity): string {
  return identity.email || identity.subject;
}

export function signInLabel(session: Session, mattrax: ProviderOption | null): string {
  return mattrax && session.provider === mattrax.identity
    ? "Mattrax SSO"
    : "Your organisation's sign-in";
}
