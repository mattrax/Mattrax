import { Schema } from "effect";
import { describe, expect, it } from "vitest";
import { ChangeEmailRequest } from "./Account.ts";
import { UploadApnsRequest } from "./Credential.ts";
import { EmailAddress } from "./Email.ts";

const decodeEmail = Schema.decodeUnknownSync(EmailAddress);

describe("email address schema", () => {
  it("trims and lowercases the canonical value", () => {
    expect(decodeEmail("  Owner@Example.COM  ")).toBe("owner@example.com");
  });

  it("accepts the address forms the identity layer accepts", () => {
    for (const address of [
      "owner@example.com",
      "first.last+tag@sub.example.co.uk",
      "a@b.co",
    ])
      expect(decodeEmail(address)).toBe(address);
  });

  it("rejects values that are not ordinary ASCII addresses", () => {
    for (const value of [
      "nonsense",
      "@example.com",
      "owner@",
      "owner@example",
      "owner@example..com",
      "owner example@example.com",
      "owner@exämple.com",
      `${"a".repeat(310)}@example.com`,
    ])
      expect(() => decodeEmail(value), value).toThrow();
  });
});

describe("request schemas that accept an email address", () => {
  it("normalises the change-email target at the API boundary", () => {
    expect(
      Schema.decodeUnknownSync(ChangeEmailRequest)({ newEmail: "  Next@Example.COM " }),
    ).toEqual({ newEmail: "next@example.com" });
  });

  it("rejects an invalid change-email target", () => {
    expect(() => Schema.decodeUnknownSync(ChangeEmailRequest)({ newEmail: "nonsense" })).toThrow();
  });

  it("normalises and validates the APNs portal email", () => {
    expect(
      Schema.decodeUnknownSync(UploadApnsRequest)({
        email: "  Push@Example.COM ",
        cert: "certificate",
      }),
    ).toEqual({ email: "push@example.com", cert: "certificate" });

    expect(() =>
      Schema.decodeUnknownSync(UploadApnsRequest)({ email: "not-an-email", cert: "certificate" }),
    ).toThrow();
  });
});
