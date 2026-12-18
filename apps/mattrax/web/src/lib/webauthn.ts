import { apiRequest, setCsrfToken } from "./auth";
function b64urlToBuffer(value: string): ArrayBuffer {
  const padding = "=".repeat((4 - (value.length % 4)) % 4);
  const binary = atob(value.replaceAll("-", "+").replaceAll("_", "/") + padding);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i);
  return bytes.buffer;
}
function bufferToB64url(value: ArrayBuffer | null): string | undefined {
  if (!value) return undefined;
  let binary = "";
  for (const byte of new Uint8Array(value)) binary += String.fromCharCode(byte);
  return btoa(binary).replaceAll("+", "-").replaceAll("/", "_").replaceAll("=", "");
}
type ChallengeResponse = { challenge_id: string; publicKey: Record<string, unknown> };
async function requestChallenge(body: Record<string, unknown>) {
  const options = await apiRequest<ChallengeResponse>("/auth/passkey/options", { method: "POST", body });
  const publicKey: Record<string, unknown> & { challenge: ArrayBuffer } = {
    ...options.publicKey, challenge: b64urlToBuffer(options.publicKey.challenge as string),
  };
  return { options, publicKey };
}
function decodeCredentialIds(entries: unknown) {
  if (!Array.isArray(entries)) return undefined;
  return (entries as Array<Record<string, unknown>>).map((entry) => ({ ...entry, id: b64urlToBuffer(entry.id as string) }));
}
export async function passkeyLogin(email: string): Promise<void> {
  const { options, publicKey } = await requestChallenge({ mode: "login", email });
  publicKey.allowCredentials = decodeCredentialIds(publicKey.allowCredentials);
  const credential = (await navigator.credentials.get({ publicKey: publicKey as unknown as PublicKeyCredentialRequestOptions })) as PublicKeyCredential | null;
  if (!credential) throw new Error("Passkey sign-in was cancelled.");
  const response = credential.response as AuthenticatorAssertionResponse;
  const result = await apiRequest<{ csrf_token?: string }>("/auth/passkey/verify", {
    method: "POST",
    body: {
      challenge_id: options.challenge_id, id: credential.id,
      authenticatorData: bufferToB64url(response.authenticatorData), signature: bufferToB64url(response.signature),
      clientDataJSON: bufferToB64url(response.clientDataJSON), userHandle: bufferToB64url(response.userHandle),
    },
  });
  if (result.csrf_token) setCsrfToken(result.csrf_token);
}
export async function passkeyRegister(): Promise<void> {
  const { options, publicKey } = await requestChallenge({ mode: "register" });
  const user = { ...(publicKey.user as Record<string, unknown>), id: b64urlToBuffer((publicKey.user as Record<string, unknown>).id as string) };
  publicKey.user = user;
  publicKey.excludeCredentials = decodeCredentialIds(publicKey.excludeCredentials);
  const credential = (await navigator.credentials.create({ publicKey: publicKey as unknown as PublicKeyCredentialCreationOptions })) as PublicKeyCredential | null;
  if (!credential) throw new Error("Passkey registration was cancelled.");
  const response = credential.response as AuthenticatorAttestationResponse;
  const transports = typeof response.getTransports === "function" ? response.getTransports() : [];
  await apiRequest("/auth/passkey/verify", {
    method: "POST",
    body: {
      challenge_id: options.challenge_id, id: credential.id, transports,
      attestationObject: bufferToB64url(response.attestationObject), clientDataJSON: bufferToB64url(response.clientDataJSON),
    },
  });
}
