import { describe, expect, it } from "vitest";
import { shouldExposeMcpPath } from "./paths.js";

describe("MCP path exposure", () => {
  it("never exposes device handover, including the token download", () => {
    expect(shouldExposeMcpPath("/api/v1/tenants/:tenantId/devices/handover")).toBe(false);
    expect(
      shouldExposeMcpPath("/api/v1/tenants/:tenantId/devices/handover/:archiveId/download"),
    ).toBe(false);
    // The impact read shares the prefix, so it is blocked by the same rule.
    expect(shouldExposeMcpPath("/api/v1/tenants/:tenantId/devices/handover-impact")).toBe(false);
  });

  it("never exposes approval administration or decision endpoints", () => {
    expect(shouldExposeMcpPath("/api/v1/tenants/:tenantId/approvals")).toBe(false);
    expect(shouldExposeMcpPath("/api/v1/tenants/:tenantId/approvals/:approvalId/approve")).toBe(
      false,
    );
    expect(shouldExposeMcpPath("/api/v1/tenants/:tenantId/approval-policies")).toBe(false);
  });

  it("never exposes per-device secret reads", () => {
    for (const path of [
      "/api/v1/tenants/:tenantId/devices/:id/recovery-key",
      "/api/v1/tenants/:tenantId/devices/:id/local-admin",
      "/api/v1/tenants/:tenantId/devices/:id/activation-lock-bypass-code",
    ]) {
      expect(shouldExposeMcpPath(path)).toBe(false);
      // Whole-segment matching, so a trailing slash or extra segment is denied too.
      expect(shouldExposeMcpPath(`${path}/`)).toBe(false);
      expect(shouldExposeMcpPath(`${path}/extra`)).toBe(false);
    }
  });

  it("never exposes account-recovery approval", () => {
    expect(shouldExposeMcpPath("/api/v1/tenants/:tenantId/recovery/approve")).toBe(false);
    expect(shouldExposeMcpPath("/api/v1/tenants/:tenantId/recovery/approve/")).toBe(false);
  });

  it("still exposes ordinary device reads and commands", () => {
    expect(shouldExposeMcpPath("/api/v1/me")).toBe(false);
    expect(shouldExposeMcpPath("/api/v1/me/deletion")).toBe(false);
    expect(shouldExposeMcpPath("/api/v1/tenants/:tenantId/devices")).toBe(true);
    expect(shouldExposeMcpPath("/api/v1/tenants/:tenantId/devices/:id")).toBe(true);
    expect(shouldExposeMcpPath("/api/v1/tenants/:tenantId/devices/:id/action")).toBe(true);
    expect(shouldExposeMcpPath("/api/v1/tenants/:tenantId/devices/:id/applications")).toBe(true);
    expect(shouldExposeMcpPath("/api/v1/tenants/:tenantId/devices/:id/effective-policy")).toBe(
      true,
    );
  });
});
