import type { Identity, Session } from "~/lib/api";

const SERVER_PROVIDER_LABELS: Record<Session["server_provider"], string> = {
  "mattrax-sso": "Mattrax SSO",
  oidc: "Server sign-in (OpenID Connect)",
  saml: "Server sign-in (SAML)",
};

export function displayName(identity: Identity): string {
  return identity.email || identity.subject;
}

export function signInLabel(session: Session): string {
  return session.via_server
    ? SERVER_PROVIDER_LABELS[session.server_provider]
    : "Your organisation's sign-in";
}
