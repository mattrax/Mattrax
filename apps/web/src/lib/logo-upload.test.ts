import { TENANT_LOGO_MAX_LENGTH } from "@mattrax/enterprise-domain/client";
import { describe, expect, it } from "vitest";
import { LOGO_UPLOAD_MAX_BYTES, logoDataUrlProblem, logoUploadProblem } from "./logo-upload";

describe("tenant logo upload", () => {
  it("accepts each image type the branding validator stores as a data URL", () => {
    for (const type of ["image/png", "image/jpeg", "image/gif", "image/webp", "image/svg+xml"]) {
      expect(logoUploadProblem({ type, size: 1024 })).toBeNull();
    }
  });

  it("rejects files that are not a supported image", () => {
    expect(logoUploadProblem({ type: "application/pdf", size: 1024 })).toContain(
      "PNG, JPEG, GIF, WebP or SVG",
    );
    expect(logoUploadProblem({ type: "image/avif", size: 1024 })).toContain(
      "PNG, JPEG, GIF, WebP or SVG",
    );
  });

  it("matches the shared 48 KB column budget", () => {
    expect(LOGO_UPLOAD_MAX_BYTES).toBe(48 * 1024);
    expect(LOGO_UPLOAD_MAX_BYTES).toBe(TENANT_LOGO_MAX_LENGTH);
  });

  it("rejects empty and oversized images before reading them", () => {
    expect(logoUploadProblem({ type: "image/png", size: 0 })).toBe("That image is empty.");
    expect(logoUploadProblem({ type: "image/png", size: LOGO_UPLOAD_MAX_BYTES + 1 })).toContain(
      "too large",
    );
    expect(logoUploadProblem({ type: "image/png", size: LOGO_UPLOAD_MAX_BYTES })).toBeNull();
  });

  it("rejects an encoded data URL that would overflow the TEXT column", () => {
    expect(logoDataUrlProblem("x".repeat(LOGO_UPLOAD_MAX_BYTES))).toBeNull();
    expect(logoDataUrlProblem("x".repeat(LOGO_UPLOAD_MAX_BYTES + 1))).toContain("too large");
  });
});
