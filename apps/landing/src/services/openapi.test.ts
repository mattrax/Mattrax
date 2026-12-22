import { describe, expect, it } from "vite-plus/test";
import { openApiSpec } from "./openapi";

describe("Cloud Services API contract", () => {
  it("documents the signed calls Mattrax servers make", () => {
    const paths = Object.keys((openApiSpec() as { paths: Record<string, unknown> }).paths);
    expect(paths).toEqual(
      expect.arrayContaining([
        "/services/api/v1/tenant-links/complete",
        "/services/api/v1/tenant-links/me/heartbeat",
        "/services/api/v1/tenant-links/me/apns/sign",
        "/services/api/v1/tenant-links/me",
      ]),
    );
  });

  it("documents the session calls the dashboard makes", () => {
    const paths = Object.keys((openApiSpec() as { paths: Record<string, unknown> }).paths);
    expect(paths).toEqual(
      expect.arrayContaining(["/services/api/v1/me/organizations", "/services/api/v1/orgs/{org}/links", "/services/api/v1/link-approvals"]),
    );
  });
});
