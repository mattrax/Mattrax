import { describe, expect, it } from "vitest";
import { R2FileNotFound, R2InternalError, toR2Error } from "./r2";

describe("toR2Error", () => {
  it("keeps the provider message instead of replacing it with a fixed string", () => {
    const error = toR2Error(new Error("The requested range is not satisfiable"));

    expect(error).toBeInstanceOf(R2InternalError);
    expect(error.message).toBe("The requested range is not satisfiable");
  });

  it("keeps the provider code for diagnostics", () => {
    const error = toR2Error({ code: "InternalError", message: "Service unavailable" });

    expect(error).toMatchObject({
      _tag: "R2InternalError",
      message: "Service unavailable",
      code: "InternalError",
    });
  });

  it("still maps missing objects to R2FileNotFound", () => {
    const error = toR2Error({ code: "NoSuchKey", message: "The specified key does not exist." });

    expect(error).toBeInstanceOf(R2FileNotFound);
    expect(error).toMatchObject({ code: "NoSuchKey" });
  });

  it("redacts bearer tokens and signed query values", () => {
    const error = toR2Error(
      new Error(
        "PUT failed for https://storage.example/object?signature=secret-signature with Bearer abc.def.ghi",
      ),
    );

    expect(error.message).not.toContain("secret-signature");
    expect(error.message).not.toContain("abc.def.ghi");
    expect(error.message).toContain("[redacted]");
  });

  it("redacts X-Amz credentials including percent-encoded equals signs", () => {
    const error = toR2Error(
      new Error(
        "GET https://bucket.r2.cloudflarestorage.com/object?X-Amz-Credential=AKIAEXAMPLE%2F20260101&X-Amz-Signature%3Ddeadbeef&X-Amz-Security-Token=temporary-token",
      ),
    );

    expect(error.message).not.toContain("AKIAEXAMPLE");
    expect(error.message).not.toContain("deadbeef");
    expect(error.message).not.toContain("temporary-token");
    expect(error.message).toContain("[redacted]");
  });

  it("falls back only when the provider supplied no message", () => {
    expect(toR2Error({}).message).toBe("R2 operation failed");
  });
});
