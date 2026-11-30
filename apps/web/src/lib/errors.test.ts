import {
  EnterpriseConflict,
  EnterpriseDbError,
  EnterpriseForbidden,
  EnterpriseInternal,
  EnterpriseNotConfigured,
  EnterprisePermissionDenied,
  EnterprisePreconditionFailed,
  EnterpriseTenantTeardownFailed,
  StepUpUnavailable,
} from "@mattrax/enterprise-domain/client";
import { describe, expect, it } from "vitest";
import { errorPresentation } from "./errors";

describe("errorPresentation", () => {
  it("maps generic backend internals to a stable server message", () => {
    const presentation = errorPresentation(new EnterpriseInternal({ message: "SQL exploded" }));

    expect(presentation).toMatchObject({ title: "Something went wrong", variant: "server" });
    expect(presentation.message).toContain("Something went wrong on our side");
    expect(presentation.message).not.toContain("SQL");
  });

  it("maps conflict and permission tags", () => {
    expect(errorPresentation(new EnterpriseConflict({ message: "Already exists" })).variant).toBe(
      "validation",
    );
    expect(errorPresentation(new EnterpriseForbidden({ message: "Nope" })).variant).toBe(
      "permission",
    );
    expect(
      errorPresentation(
        new EnterprisePermissionDenied({
          message: "Your role (Helpdesk) does not include devices.write.",
          permission: "devices.write",
          roleName: "Helpdesk",
          roleKind: "built-in",
        }),
      ),
    ).toMatchObject({ variant: "permission", message: expect.stringContaining("Helpdesk") });
  });

  it("understands raw { error } route envelopes", () => {
    expect(errorPresentation({ error: "SSO is not available" }).message).toBe(
      "SSO is not available",
    );
  });

  it("uses a fixed message for server-only failures", () => {
    const presentation = errorPresentation(
      new EnterpriseDbError({ message: "connection refused" }),
    );

    expect(presentation.message).not.toContain("connection refused");
    expect(presentation.variant).toBe("server");
  });

  it("keeps backend-authored recovery text for a tagged conflict", () => {
    const presentation = errorPresentation(
      new EnterpriseConflict({
        message: "This tenant cannot be deleted while it owns devices.",
      }),
    );

    expect(presentation).toMatchObject({
      tag: "EnterpriseConflict",
      variant: "validation",
      message: "This tenant cannot be deleted while it owns devices.",
    });
  });

  it("exposes the winning record from a failed precondition", () => {
    const presentation = errorPresentation(
      new EnterprisePreconditionFailed({
        message: "This policy changed while you were editing it.",
        current: {
          id: "pol_1",
          name: "Baseline policy",
          updatedAt: "2026-11-29T08:00:00.000Z",
        },
      }),
    );

    expect(presentation.current).toEqual({
      id: "pol_1",
      name: "Baseline policy",
      updatedAt: "2026-11-29T08:00:00.000Z",
    });
    expect(presentation.details).toEqual([
      'The latest version is "Baseline policy", updated 2026-11-29T08:00:00.000Z.',
    ]);
  });

  it("names the failed teardown step instead of calling it a network problem", () => {
    const presentation = errorPresentation(
      new EnterpriseTenantTeardownFailed({
        message: "Device offline while removing enrolment.",
        step: "enrolment",
      }),
    );

    expect(presentation).toMatchObject({
      tag: "EnterpriseTenantTeardownFailed",
      variant: "server",
      message: "Device offline while removing enrolment.",
      step: "enrolment",
    });
    expect(presentation.variant).not.toBe("network");
    expect(presentation.details).toContain("Failed step: enrolment.");
  });

  it("treats a retryable step-up outage as a server problem", () => {
    const presentation = errorPresentation(
      new StepUpUnavailable({
        message: "The passkey service is restarting.",
        reason: "storage",
        retryable: true,
      }),
    );

    expect(presentation).toMatchObject({
      variant: "server",
      message: "The passkey service is restarting.",
    });
  });

  it("keeps an unconfigured step-up method out of the retry loop", () => {
    const presentation = errorPresentation(
      new StepUpUnavailable({
        message: "No passkey is enrolled for this account.",
        reason: "configuration",
        retryable: false,
      }),
    );

    expect(presentation).toMatchObject({
      variant: "configuration",
      message: "No passkey is enrolled for this account.",
    });
  });

  it("presents missing billing configuration as a setup step, not an outage", () => {
    const presentation = errorPresentation(
      new EnterpriseNotConfigured({
        message: "Billing is not configured for this deployment. Add Stripe credentials to enable it.",
      }),
    );

    expect(presentation).toMatchObject({
      tag: "EnterpriseNotConfigured",
      variant: "configuration",
      message:
        "Billing is not configured for this deployment. Add Stripe credentials to enable it.",
    });
  });

  it("does not call a domain message about an offline device a network failure", () => {
    const presentation = errorPresentation({ message: "The device is offline." });

    expect(presentation).toMatchObject({
      variant: "validation",
      message: "The device is offline.",
    });
  });

  it("does not treat a transport wrapper as a domain tag", () => {
    const presentation = errorPresentation({
      _tag: "HttpClientError",
      message: "GET https://internal.example/api failed",
    });

    expect(presentation.tag).toBeUndefined();
    expect(presentation.variant).toBe("network");
    expect(presentation.message).not.toContain("https://");
  });

  it("redacts credentials from a safe backend message", () => {
    const presentation = errorPresentation(
      new EnterpriseConflict({
        message: "The callback token=super-secret was rejected.",
      }),
    );

    expect(presentation.message).toContain("[redacted]");
    expect(presentation.message).not.toContain("super-secret");
  });

  it("maps recovery and cutover errors to validation copy", () => {
    expect(
      errorPresentation({ _tag: "RecoveryRejected", message: "That code is no longer valid." }),
    ).toMatchObject({
      tag: "RecoveryRejected",
      variant: "validation",
      message: "That code is no longer valid.",
    });
    expect(errorPresentation({ _tag: "CutoverArchiveError", message: "Bad archive." })).toMatchObject(
      { tag: "CutoverArchiveError", variant: "validation", message: "Bad archive." },
    );
  });

  it("shows the correlation reference for an unexpected failure", () => {
    const presentation = errorPresentation(
      new EnterpriseInternal({
        message: "SQL exploded (Reference: mtrx-abc123)",
      }),
    );

    expect(presentation).toMatchObject({ variant: "server", reference: "mtrx-abc123" });
    expect(presentation.message).toContain("Reference: mtrx-abc123");
    expect(presentation.message).not.toContain("SQL");
  });
});
