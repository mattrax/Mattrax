import { describe, expect, it } from "vitest";
import { Schema } from "effect";
import { ApnsPrivateKeyJwk } from "@mattrax/crypto";

const privateKey = {
  kty: "RSA",
  n: "modulus",
  e: "AQAB",
  d: "private-exponent",
  p: "prime-1",
  q: "prime-2",
};

describe("ApnsPrivateKeyJwk", () => {
  it("decodes a stored RSA private key", () => {
    expect(Schema.decodeUnknownSync(ApnsPrivateKeyJwk)(privateKey)).toEqual(privateKey);
  });

  it("drops members a stored key does not need", () => {
    expect(
      Schema.decodeUnknownSync(ApnsPrivateKeyJwk)({ ...privateKey, unexpected: "ignored" }),
    ).toEqual(privateKey);
  });

  it.each([
    ["a symmetric key", { kty: "oct", k: "secret" }],
    ["an incomplete RSA key", { kty: "RSA", n: "modulus", e: "AQAB" }],
    ["a missing key type", { n: "modulus", e: "AQAB", d: "private-exponent" }],
  ])("rejects %s", (_label, value) => {
    expect(() => Schema.decodeUnknownSync(ApnsPrivateKeyJwk)(value)).toThrow();
  });
});
