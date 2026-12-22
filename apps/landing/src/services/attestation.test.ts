import { describe, expect, it } from "vite-plus/test";
import { attestationMessage, checkPlatformAttestation } from "./attestation";
import { Effect } from "effect";
import { bytesToBase64Url } from "./signing";

const fields = {
  code: "ABCD-EFGH-JKLM",
  origin: "https://manage.mattrax.app",
  tenantId: "contoso",
  publicKey: "cHVibGljLWtleQ==",
};

const platform = async () => {
  const pair = (await crypto.subtle.generateKey({ name: "ML-DSA-65" }, true, ["sign", "verify"])) as CryptoKeyPair;
  const publicKey = Buffer.from(new Uint8Array(await crypto.subtle.exportKey("raw-public" as "raw", pair.publicKey))).toString("base64");
  const sign = async (message: string) =>
    bytesToBase64Url(new Uint8Array(await crypto.subtle.sign({ name: "ML-DSA-65" }, pair.privateKey, new TextEncoder().encode(message))));
  return { key: { keyId: "platform:1", publicKey }, sign };
};

describe("platform attestation", () => {
  it("accepts a signature over every completion field", async () => {
    const { key, sign } = await platform();
    const signature = await sign(attestationMessage(fields));
    const valid = await Effect.runPromise(checkPlatformAttestation(key, { key_id: "platform:1", signature }, fields));
    expect(valid).toBe(true);
  });

  it.each([
    ["the origin", { ...fields, origin: "https://evil.example.com" }],
    ["the tenant", { ...fields, tenantId: "fabrikam" }],
    ["the code", { ...fields, code: "WXYZ-WXYZ-WXYZ" }],
    ["the public key", { ...fields, publicKey: "b3RoZXI=" }],
  ])("rejects a signature when %s changes", async (_, changed) => {
    const { key, sign } = await platform();
    const signature = await sign(attestationMessage(fields));
    const valid = await Effect.runPromise(checkPlatformAttestation(key, { key_id: "platform:1", signature }, changed));
    expect(valid).toBe(false);
  });

  it("rejects a missing attestation or a different key ID", async () => {
    const { key, sign } = await platform();
    const signature = await sign(attestationMessage(fields));
    expect(await Effect.runPromise(checkPlatformAttestation(key, undefined, fields))).toBe(false);
    expect(await Effect.runPromise(checkPlatformAttestation(key, { key_id: "platform:2", signature }, fields))).toBe(false);
  });
});
