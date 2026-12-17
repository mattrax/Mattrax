import { apiRequest, setCsrfToken } from "./auth";

function b64urlToBuffer(value: string): ArrayBuffer {
  const padding = "=".repeat((4 - (value.length % 4)) % 4);
  const base64 = value.replaceAll("-", "+").replaceAll("_", "/") + padding;
  const binary = atob(base64);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i);
  return bytes.buffer;
}

function bufferToB64url(value: ArrayBuffer | null): string | undefined {
  if (!value) return undefined;
  const bytes = new Uint8Array(value);
  let binary = "";
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return btoa(binary).replaceAll("+", "-").replaceAll("/", "_").replaceAll("=", "");
}

type ChallengeResponse = { challenge_id: string; publicKey: Record<string, unknown> };

export async function passkeyLogin(email: string): Promise<void> {
  const options = await apiRequest<ChallengeResponse>("/auth/passkey/options", {
    method: "POST",
    body: { mode: "login", email },
  });
  const publicKey = { ...options.publicKey } as Record<string, unknown>;
  publicKey.challenge = b64urlToBuffer(publicKey.challenge as string);
  if (Array.isArray(publicKey.allowCredentials)) {
    publicKey.allowCredentials = (publicKey.allowCredentials as Array<Record<string, unknown>>).map(
      (entry) => ({ ...entry, id: b64urlToBuffer(entry.id as string) }),
    );
  }
  const credential = (await navigator.credentials.get({ publicKey: publicKey as unknown as PublicKeyCredentialRequestOptions })) as PublicKeyCredential | null;
  if (!credential) throw new Error("Passkey sign-in was cancelled.");
  const response = credential.response as AuthenticatorAssertionResponse;
  const result = await apiRequest<{ csrf_token?: string }>("/auth/passkey/verify", {
    method: "POST",
    body: {
      challenge_id: options.challenge_id,
      id: credential.id,
      authenticatorData: bufferToB64url(response.authenticatorData),
      signature: bufferToB64url(response.signature),
      clientDataJSON: bufferToB64url(response.clientDataJSON),
      userHandle: bufferToB64url(response.userHandle),
    },
  });
  if (result.csrf_token) setCsrfToken(result.csrf_token);
}

export async function passkeyRegister(): Promise<void> {
  const options = await apiRequest<ChallengeResponse>("/auth/passkey/options", {
    method: "POST",
    body: { mode: "register" },
  });
  const publicKey = { ...options.publicKey } as Record<string, unknown>;
  publicKey.challenge = b64urlToBuffer(publicKey.challenge as string);
  const user = { ...(publicKey.user as Record<string, unknown>) };
  user.id = b64urlToBuffer(user.id as string);
  publicKey.user = user;
  if (Array.isArray(publicKey.excludeCredentials)) {
    publicKey.excludeCredentials = (publicKey.excludeCredentials as Array<Record<string, unknown>>).map(
      (entry) => ({ ...entry, id: b64urlToBuffer(entry.id as string) }),
    );
  }
  const credential = (await navigator.credentials.create({ publicKey: publicKey as unknown as PublicKeyCredentialCreationOptions })) as PublicKeyCredential | null;
  if (!credential) throw new Error("Passkey registration was cancelled.");
  const response = credential.response as AuthenticatorAttestationResponse;
  const transports = typeof response.getTransports === "function" ? response.getTransports() : [];
  await apiRequest("/auth/passkey/verify", {
    method: "POST",
    body: {
      challenge_id: options.challenge_id,
      id: credential.id,
      transports,
      attestationObject: bufferToB64url(response.attestationObject),
      clientDataJSON: bufferToB64url(response.clientDataJSON),
    },
  });
}