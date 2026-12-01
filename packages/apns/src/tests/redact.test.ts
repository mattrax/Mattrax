import { describe, expect, it } from "vitest";
import { describeApnsFailure, redactApnsDiagnostics } from "../redact.js";

describe("redactApnsDiagnostics", () => {
  it("redacts emails, JWTs, bearer tokens and PEM blocks", () => {
    const message = redactApnsDiagnostics(
      "user@corp.test -----BEGIN PRIVATE KEY----- abc -----END PRIVATE KEY----- eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.sig Bearer abc.def",
    );

    expect(message).toBe("[email] [pem] [token] Bearer [token]");
  });

  it("redacts query, JSON and header style assignments", () => {
    expect(redactApnsDiagnostics("APNs rejected push: token=SECRET")).toBe(
      "APNs rejected push: token=[redacted]",
    );
    expect(redactApnsDiagnostics("token%3DSECRET")).toBe("token%3D[redacted]");
    expect(redactApnsDiagnostics('{"reason":"BadDeviceToken","token":"SECRET"}')).toBe(
      '{"reason":"BadDeviceToken","token":"[redacted]"}',
    );
    expect(redactApnsDiagnostics("password: hunter2")).toBe("password: [redacted]");
    expect(redactApnsDiagnostics('"privateKeyPem": "abc"')).toBe('"privateKeyPem": "[redacted]"');
  });

  it("redacts a truncated PEM block to the end", () => {
    expect(redactApnsDiagnostics("key -----BEGIN PRIVATE KEY----- abc")).toBe("key [pem]");
  });

  it("removes control characters and collapses whitespace", () => {
    expect(redactApnsDiagnostics("bad\n\nmessage\u0000here")).toBe("bad message here");
  });

  it("bounds the input before redacting and the output after", () => {
    const message = redactApnsDiagnostics("x".repeat(100_000));

    expect(message.length).toBe(255);
  });

  it("returns an empty string for empty input", () => {
    expect(redactApnsDiagnostics("")).toBe("");
    expect(redactApnsDiagnostics("  ")).toBe("");
  });
});

describe("describeApnsFailure", () => {
  it("extracts an Error message and applies the fallback when empty", () => {
    expect(describeApnsFailure(new Error("token=SECRET"), "APNs relay failed")).toBe(
      "token=[redacted]",
    );
    expect(describeApnsFailure(new Error(""), "APNs relay failed")).toBe("APNs relay failed");
  });

  it("serialises plain values", () => {
    expect(describeApnsFailure({ token: "SECRET" }, "APNs relay failed")).toBe(
      '{"token":"[redacted]"}',
    );
  });
});
