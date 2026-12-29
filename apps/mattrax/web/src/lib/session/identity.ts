import type { Actor, SignInProvider } from "~/lib/api/api";

export function displayName(actor: Actor): string {
  return actor.email || actor.subject;
}

export function signInLabel(actor: Actor, mattrax: SignInProvider | null): string {
  return mattrax && actor.provider === mattrax.identity
    ? "Mattrax SSO"
    : "Your organisation's sign-in";
}
