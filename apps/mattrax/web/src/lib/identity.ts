import type { Actor, ProviderOption } from "~/lib/api";

export function displayName(actor: Actor): string {
  return actor.email || actor.subject;
}

export function signInLabel(actor: Actor, mattrax: ProviderOption | null): string {
  return mattrax && actor.provider === mattrax.identity
    ? "Mattrax SSO"
    : "Your organisation's sign-in";
}
