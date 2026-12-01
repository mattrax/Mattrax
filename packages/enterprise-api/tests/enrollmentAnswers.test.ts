import { describe, expect, it } from "vitest";
import { createEnterpriseService } from "@mattrax/enterprise-api";
import {
  makeDb,
  makeTestEnterpriseConfig,
  makeTestR2,
  runEffect,
  schema,
} from "./helpers.js";

const now = new Date("2026-11-20T10:00:00.000Z");

const organizationId = "org-1";

const attribute = {
  id: "attr-1",
  organizationId,
  key: "cost_centre",
  label: "Cost centre",
  type: "text",
  options: null,
  required: false,
  visibility: "visible",
  source: "manual",
  scriptId: null,
  scriptOutputKey: null,
  sortOrder: 0,
  createdAt: now,
  updatedAt: now,
};

const device = {
  id: "device-1",
  organizationId,
  proto: "apple",
  status: "enrolled",
  name: "MacBook",
  serial: "C02XYZ",
  enrolledAt: now,
  lastSeenAt: now,
};

const context = () => {
  const db = makeDb({
    organization: [
      {
        id: organizationId,
        name: "Acme",
        slug: "acme",
        scriptsEnabled: true,
        requireMfa: false,
        localAccountHealthEnabled: true,
        createdAt: now,
        updatedAt: now,
      },
    ],
    device: [device],
    attribute_definition: [attribute],
    enrollment_question: [
      {
        id: "question-1",
        organizationId,
        attributeId: attribute.id,
        prompt: null,
        required: false,
        sortOrder: 0,
        createdAt: now,
        updatedAt: now,
      },
    ],
    enterprise_enrollment: [
      {
        id: "enrollment-1",
        organizationId,
        code: null,
        enrollmentAccess: "open",
        enabledApple: true,
        enabledWindows: true,
        enabledAndroid: false,
        enabledAssetTag: false,
        maxDevices: 100,
        createdAt: now,
        updatedAt: now,
      },
    ],
  });

  const service = createEnterpriseService(
    makeTestEnterpriseConfig({
      db,
      schema,
      origin: "https://enterprise.test",
      // SAFETY: the public enrollment endpoint never reads the session.
      r2: makeTestR2(),
      // SAFETY: the fake implements only the auth methods these handlers use.
      auth: {} as never,
      authSecret: "enrollment-test-secret",
    }),
  );

  return { db, service };
};

describe("submitEnrollmentAnswers", () => {
  it("applies answers for an existing device before responding", async () => {
    const { db, service } = context();

    const result = await runEffect(
      service.submitEnrollmentAnswers("enrollment-1", {
        serial: "C02XYZ",
        answers: { cost_centre: "EMEA" },
      }),
    );

    expect(result).toEqual({ status: "ok", stored: 1 });

    // The answer is applied on the submission write path, not left for a
    // later read to claim, and the pending row is consumed.
    expect(db.store.enrollment_answer).toEqual([]);
    expect(db.store.device_attribute).toEqual([
      expect.objectContaining({
        deviceId: "device-1",
        attributeId: "attr-1",
        organizationId,
        value: "EMEA",
        updatedByAccountId: null,
      }),
    ]);
    expect(
      db.store.audit_log.some((row) => row.action === "device.attributes_updated"),
    ).toBe(true);
  });

  it("keeps answers pending when no device has the serial yet", async () => {
    const { db, service } = context();

    await runEffect(
      service.submitEnrollmentAnswers("enrollment-1", {
        serial: "NOT-ENROLLED-YET",
        answers: { cost_centre: "EMEA" },
      }),
    );

    expect(db.store.enrollment_answer).toHaveLength(1);
    expect(db.store.device_attribute).toEqual([]);
  });
});
