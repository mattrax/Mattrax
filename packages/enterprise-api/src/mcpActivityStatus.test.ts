import { describe, expect, it } from "vitest";
import { mcpActivityErrorStatus } from "./enterpriseHandlers.ts";

describe("MCP activity error status", () => {
  it("reports the endpoint's declared status instead of a second mapping", () => {
    expect(mcpActivityErrorStatus({ _tag: "EnterpriseBadRequest" })).toBe(400);
    expect(mcpActivityErrorStatus({ _tag: "EnterpriseUnauthorized" })).toBe(401);
    expect(mcpActivityErrorStatus({ _tag: "EnterpriseForbidden" })).toBe(403);
    expect(mcpActivityErrorStatus({ _tag: "EnterprisePermissionDenied" })).toBe(403);
    expect(mcpActivityErrorStatus({ _tag: "StepUpRequired" })).toBe(403);
    expect(mcpActivityErrorStatus({ _tag: "ApprovalRequired" })).toBe(403);
    expect(mcpActivityErrorStatus({ _tag: "EnterpriseNotFound" })).toBe(404);
    expect(mcpActivityErrorStatus({ _tag: "EnterpriseR2FileNotFound" })).toBe(404);
    expect(mcpActivityErrorStatus({ _tag: "EnterpriseConflict" })).toBe(409);
    expect(mcpActivityErrorStatus({ _tag: "EnterpriseLastTenantAccount" })).toBe(409);
    expect(mcpActivityErrorStatus({ _tag: "EnterpriseTenantHasMembers" })).toBe(409);
    expect(mcpActivityErrorStatus({ _tag: "EnterpriseTenantTeardownFailed" })).toBe(409);
    expect(mcpActivityErrorStatus({ _tag: "EnterprisePreconditionFailed" })).toBe(412);
    expect(mcpActivityErrorStatus({ _tag: "EnterpriseUpstreamError" })).toBe(502);
    expect(mcpActivityErrorStatus({ _tag: "EnterpriseStripeError" })).toBe(502);
    expect(mcpActivityErrorStatus({ _tag: "EnterpriseNotConfigured" })).toBe(503);
    expect(mcpActivityErrorStatus({ _tag: "StepUpUnavailable" })).toBe(503);
  });

  it("keeps the generic server-error fallback for unmodelled failures", () => {
    expect(mcpActivityErrorStatus({ _tag: "EnterpriseDbError" })).toBe(500);
    expect(mcpActivityErrorStatus(new Error("unexpected"))).toBe(500);
    expect(mcpActivityErrorStatus(undefined)).toBe(500);
  });
});
