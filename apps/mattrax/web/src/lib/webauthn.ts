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

type CredentialDescriptorJson = {
  id: string;
  type: PublicKeyCredentialType;
  transports?: AuthenticatorTransport[];
};

type ChallengeResponse<Options> = { challenge_id: string; publicKey: Options };

type PublicKeyRequestOptionsJson = {
  challenge: string;
  rpId?: string;
  allowCredentials?: CredentialDescriptorJson[];
  timeout?: number;
  userVerification?: UserVerificationRequirement;
  extensions?: AuthenticationExtensionsClientInputs;
};

type PublicKeyCreationOptionsJson = {
  challenge: string;
  rp: PublicKeyCredentialRpEntity;
  user: { id: string; name: string; displayName: string };
  pubKeyCredParams: PublicKeyCredentialParameters[];
  timeout?: number;
  attestation?: AttestationConveyancePreference;
  authenticatorSelection?: AuthenticatorSelectionCriteria;
  excludeCredentials?: CredentialDescriptorJson[];
  extensions?: AuthenticationExtensionsClientInputs;
};

export async function passkeyLogin(email: string): Promise<void> {
  const options = await apiRequest<ChallengeResponse<PublicKeyRequestOptionsJson>>("/auth/passkey/options", {
    method: "POST",
    body: { mode: "login", email },
  });
  const { challenge, allowCredentials, ...rest } = options.publicKey;
  const publicKey: PublicKeyCredentialRequestOptions = {
    ...rest,
    challenge: b64urlToBuffer(challenge),
  };
  if (allowCredentials) {
    publicKey.allowCredentials = allowCredentials.map((entry) => ({
      ...entry,
      id: b64urlToBuffer(entry.id),
    }));
  }
  const credential = await navigator.credentials.get({ publicKey });
  if (!credential) throw new Error("Passkey sign-in was cancelled.");
  const passkey = credential as PublicKeyCredential;
  const response = passkey.response as AuthenticatorAssertionResponse;
  const result = await apiRequest<{ csrf_token?: string }>("/auth/passkey/verify", {
    method: "POST",
    body: {
      challenge_id: options.challenge_id,
      id: passkey.id,
      authenticatorData: bufferToB64url(response.authenticatorData),
      signature: bufferToB64url(response.signature),
      clientDataJSON: bufferToB64url(response.clientDataJSON),
      userHandle: bufferToB64url(response.userHandle),
    },
  });
  if (result.csrf_token) setCsrfToken(result.csrf_token);
}

export async function passkeyRegister(): Promise<void> {
  const options = await apiRequest<ChallengeResponse<PublicKeyCreationOptionsJson>>("/auth/passkey/options", {
    method: "POST",
    body: { mode: "register" },
  });
  const { challenge, user, excludeCredentials, ...rest } = options.publicKey;
  const publicKey: PublicKeyCredentialCreationOptions = {
    ...rest,
    challenge: b64urlToBuffer(challenge),
    user: { ...user, id: b64urlToBuffer(user.id) },
  };
  if (excludeCredentials) {
    publicKey.excludeCredentials = excludeCredentials.map((entry) => ({
      ...entry,
      id: b64urlToBuffer(entry.id),
    }));
  }
  const credential = await navigator.credentials.create({ publicKey });
  if (!credential) throw new Error("Passkey registration was cancelled.");
  const passkey = credential as PublicKeyCredential;
  const response = passkey.response as AuthenticatorAttestationResponse;
  const transports = typeof response.getTransports === "function" ? response.getTransports() : [];
  await apiRequest("/auth/passkey/verify", {
    method: "POST",
    body: {
      challenge_id: options.challenge_id,
      id: passkey.id,
      transports,
      attestationObject: bufferToB64url(response.attestationObject),
      clientDataJSON: bufferToB64url(response.clientDataJSON),
    },
  });
}
