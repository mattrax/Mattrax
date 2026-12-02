import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import { recorder } from "../../config/testing/recorder.ts";
import { signToken, verifyToken } from "./tokens.js";
import type { TokenPayloadFor, TokenPurpose } from "./tokens.js";

const secret = "token-test-secret";

const base64Url = (bytes: Uint8Array) =>
  btoa(String.fromCharCode(...bytes))
    .replaceAll("+", "-")
    .replaceAll("/", "_")
    .replaceAll("=", "");

/** Sign an arbitrary body so malformed JSON/schema tests reach the decoder. */
const signBody = async (body: string) => {
  const key = await crypto.subtle.importKey(
    "raw",
    new TextEncoder().encode(secret),
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign"],
  );
  const signature = await crypto.subtle.sign("HMAC", key, new TextEncoder().encode(body));

  return `${body}.${base64Url(new Uint8Array(signature))}`;
};

/** Sign arbitrary JSON without the purpose-keyed TypeScript contract. */
const signRaw = (payload: unknown) =>
  signBody(base64Url(new TextEncoder().encode(JSON.stringify(payload))));

const expectTokenError = async (effect: Effect.Effect<unknown, unknown>, reason: string) => {
  await expect(Effect.runPromise(effect)).rejects.toMatchObject({ _tag: "TokenError", reason });
};

const stepUpGrant: TokenPayloadFor<"step-up-grant"> = {
  sub: "user-1",
  email: "owner@example.com",
  exp: 1_000,
  purpose: "step-up-grant",
  sid: "session-1",
  action: "tenant-delete",
  method: "passkey",
  credentialId: "passkey-1",
};

const stepUpFlow: TokenPayloadFor<"step-up-flow"> = {
  sub: "user-1",
  email: "owner@example.com",
  exp: 1_000,
  purpose: "step-up-flow",
  sid: "session-1",
  action: "tenant-delete",
  flowId: "flow-1",
  verifier: "verifier-1",
  requestBindingExpiresAtMillis: 1_000,
};

const ssr: TokenPayloadFor<"ssr"> = {
  sub: "user-1",
  email: "owner@example.com",
  exp: 1_000,
  purpose: "ssr",
  sid: "session-1",
  ch: "cookie-fingerprint",
  name: "Owner",
  emailVerified: true,
  iat: 0,
  ver: "revision-1",
  account: { id: "user-1" },
  tenants: [{ id: "tenant-1" }],
};

const ssrRevision: TokenPayloadFor<"ssr-rev"> = {
  sub: "session-1",
  email: "",
  exp: 1_000,
  purpose: "ssr-rev",
  sid: "session-1",
  ver: "revision-1",
  iat: 0,
};

const ssoAssertion: TokenPayloadFor<"sso-assertion"> = {
  sub: "user-1",
  email: "owner@example.com",
  exp: 1_000,
  purpose: "sso-assertion",
  tenantId: "tenant-1",
  jti: "assertion-1",
};

const ssoState: TokenPayloadFor<"sso-state"> = {
  sub: "tenant-1",
  email: "sso-state",
  exp: 1_000,
  purpose: "sso-state",
  transaction: {
    issuer: "https://login.microsoftonline.com/tenant-1/v2.0",
    clientId: "client-id",
    state: "state-1",
    codeVerifier: "verifier-1",
    redirectUri: "https://app.test/api/v1/sso/azure/callback",
    requestedAt: 0,
    nonce: "nonce-1",
  },
  returnTo: "/devices",
};

const appleByodState: TokenPayloadFor<"apple-byod-sso-state"> = {
  sub: "tenant-1",
  email: "student@school.example",
  exp: 1_000,
  purpose: "apple-byod-sso-state",
  tenantId: "tenant-1",
  transaction: {
    issuer: "https://login.microsoftonline.com/tenant-1/v2.0",
    clientId: "client-id",
    state: "state-1",
    codeVerifier: "verifier-1",
    redirectUri: "https://app.test/api/v1/sso/azure/callback",
    requestedAt: 0,
    nonce: "nonce-1",
  },
  challengeId: "challenge-1",
};

const adeProfile: TokenPayloadFor<"ade-profile"> = {
  sub: "tenant-1",
  email: "ade-profile",
  exp: 1_000,
  purpose: "ade-profile",
  tenantId: "tenant-1",
  serial: "SERIAL-1",
  profileUuid: "profile-1",
};

const androidSignup: TokenPayloadFor<"android-signup"> = {
  sub: "tenant-1",
  email: "android-signup",
  exp: 1_000,
  purpose: "android-signup",
  nonce: "nonce-1",
};

const emailVerifyCode: TokenPayloadFor<"email-verify-code"> = {
  sub: "user-1",
  email: "owner@example.com",
  exp: 1_000,
  purpose: "email-verify-code",
  codeHash: "code-hash",
};

const emailVerify: TokenPayloadFor<"email-verify"> = {
  sub: "user-1",
  email: "owner@example.com",
  exp: 1_000,
  purpose: "email-verify",
};

const realtimeStream: TokenPayloadFor<"realtime-stream"> = {
  sub: "user-1",
  email: "",
  exp: 1_000,
  purpose: "realtime-stream",
  tenantId: "tenant-1",
  ver: "revision-1",
  sid: "session-1",
};

const samples = {
  "step-up-grant": stepUpGrant,
  "step-up-flow": stepUpFlow,
  ssr,
  "ssr-rev": ssrRevision,
  "sso-assertion": ssoAssertion,
  "sso-state": ssoState,
  "apple-byod-sso-state": appleByodState,
  "ade-profile": adeProfile,
  "android-signup": androidSignup,
  "email-verify-code": emailVerifyCode,
  "email-verify": emailVerify,
  "realtime-stream": realtimeStream,
} as const satisfies { [Purpose in TokenPurpose]: TokenPayloadFor<Purpose> };

const sign = <Purpose extends TokenPurpose>(purpose: Purpose) =>
  Effect.runPromise(signToken(secret, samples[purpose] as TokenPayloadFor<Purpose>));

const expectRoundTrip = async <Purpose extends TokenPurpose>(
  purpose: Purpose,
  payload: TokenPayloadFor<Purpose>,
) => {
  const token = await Effect.runPromise(signToken(secret, payload));

  await expect(Effect.runPromise(verifyToken(secret, token, purpose))).resolves.toEqual(payload);
};

describe("enterprise token codec", () => {
  it("round-trips every purpose-specific member", async () => {
    await expectRoundTrip("step-up-grant", stepUpGrant);
    await expectRoundTrip("step-up-flow", stepUpFlow);
    await expectRoundTrip("ssr", ssr);
    await expectRoundTrip("ssr-rev", ssrRevision);
    await expectRoundTrip("sso-assertion", ssoAssertion);
    await expectRoundTrip("sso-state", ssoState);
    await expectRoundTrip("apple-byod-sso-state", appleByodState);
    await expectRoundTrip("ade-profile", adeProfile);
    await expectRoundTrip("android-signup", androidSignup);
    await expectRoundTrip("email-verify-code", emailVerifyCode);
    await expectRoundTrip("email-verify", emailVerify);
    await expectRoundTrip("realtime-stream", realtimeStream);
  });

  it("returns a typed error for malformed token structure and base64", async () => {
    for (const token of ["", "missing-signature", "a.b.c", "body.%%%"])
      await expectTokenError(verifyToken(secret, token, "sso-assertion"), "malformed");
  });

  it("returns a typed error for a tampered signature", async () => {
    const token = await sign("step-up-grant");
    const [body] = token.split(".");

    await expectTokenError(
      verifyToken(secret, `${body}.${base64Url(new Uint8Array(32))}`, "step-up-grant"),
      "invalid_signature",
    );
  });

  it("returns a typed error for malformed JSON and invalid payloads", async () => {
    const json = base64Url(new TextEncoder().encode("not-json"));
    const wrongBase = base64Url(
      new TextEncoder().encode(JSON.stringify({ ...emailVerify, sub: 42 })),
    );
    const missingMemberFields = base64Url(
      new TextEncoder().encode(
        JSON.stringify({
          sub: "user-1",
          email: "owner@example.com",
          exp: 1_000,
          purpose: "step-up-grant",
        }),
      ),
    );

    await expectTokenError(
      verifyToken(secret, await signBody(json), "email-verify"),
      "invalid_payload",
    );
    await expectTokenError(
      verifyToken(secret, await signBody(wrongBase), "email-verify"),
      "invalid_payload",
    );
    await expectTokenError(
      verifyToken(secret, await signBody(missingMemberFields), "step-up-grant"),
      "invalid_payload",
    );
  });

  it("rejects a token minted for another purpose", async () => {
    const grant = await sign("step-up-grant");
    const sso = await sign("sso-assertion");
    const byod = await sign("apple-byod-sso-state");

    // A grant and a flow share several field names, so only the purpose
    // discriminator and the schema kept per member prevent a cross-read.
    await expectTokenError(verifyToken(secret, grant, "step-up-flow"), "invalid_payload");
    await expectTokenError(verifyToken(secret, sso, "ssr"), "invalid_payload");
    await expectTokenError(verifyToken(secret, byod, "sso-state"), "invalid_payload");
  });

  it("rejects every field of one member when only the purpose literal differs", async () => {
    // Both payloads carry every field the verifier requires. Only the signed
    // purpose literal distinguishes them, so these fail solely on purpose.
    const wrongGrant = await signRaw({ ...stepUpGrant, purpose: "step-up-flow" });
    const wrongByod = await signRaw({ ...appleByodState, purpose: "sso-state" });

    await expectTokenError(verifyToken(secret, wrongGrant, "step-up-grant"), "invalid_payload");
    await expectTokenError(
      verifyToken(secret, wrongByod, "apple-byod-sso-state"),
      "invalid_payload",
    );
  });

  it("narrows the payload to the purpose that was verified", async () => {
    const grant = await sign("step-up-grant");
    const payload = await Effect.runPromise(verifyToken(secret, grant, "step-up-grant"));

    const readGrant = (value: typeof payload) => value.method;

    expect(readGrant(payload)).toBe("passkey");
    // @ts-expect-error a step-up grant does not carry a BYOD challenge id
    void payload.challengeId;
    // @ts-expect-error a step-up grant does not carry an SSR session fingerprint
    void payload.ch;
    // @ts-expect-error a verifier needs at least one purpose
    void verifyToken(secret, grant, []);
  });

  it("returns a typed error when WebCrypto rejects", async () => {
    type Verify = typeof crypto.subtle.verify;
    const originalVerify = crypto.subtle.verify;
    const verify = recorder<Parameters<Verify>, ReturnType<Verify>>().mockRejectedValueOnce(
      new Error("crypto unavailable"),
    );
    crypto.subtle.verify = verify as Verify;

    try {
      const token = await sign("step-up-grant");

      await expectTokenError(verifyToken(secret, token, "step-up-grant"), "crypto");
    } finally {
      crypto.subtle.verify = originalVerify;
    }
  });

  it("returns a typed error when a payload cannot be serialized", async () => {
    class Cyclic {
      readonly self = this;
    }

    await expectTokenError(signToken(secret, { ...ssr, account: new Cyclic() }), "invalid_payload");
  });

  it("verifies a token offered to a callback that accepts several purposes", async () => {
    const byod = await sign("apple-byod-sso-state");
    const state = await sign("sso-state");

    const readPurpose = async (token: string) => {
      const payload = await Effect.runPromise(
        verifyToken(secret, token, ["apple-byod-sso-state", "sso-state"] as const),
      );

      return payload.purpose;
    };

    await expect(readPurpose(byod)).resolves.toBe("apple-byod-sso-state");
    await expect(readPurpose(state)).resolves.toBe("sso-state");
  });
});
