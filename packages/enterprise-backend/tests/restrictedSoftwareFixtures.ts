import { makeDb } from "./helpers.js";

/**
 * Fixtures shared by the restricted-software query tests. Every row matches the
 * production schema closely enough for the in-memory fake, and the tracked
 * database records each executed select so a test can prove a query is
 * bounded rather than materialising the tenant's whole fleet or history.
 */

export const now = new Date("2026-11-24T10:00:00.000Z");

export const organization = (id: string, name: string) => ({
  id,
  name,
  displayName: name,
  supportEmail: null,
});

export const device = (id: string, organizationId: string) => ({
  id,
  organizationId,
  proto: "apple" as const,
  status: "enrolled" as const,
  name: "MacBook",
  osEdition: "macOS",
});

export const ruleBase = {
  id: "rule-1",
  organizationId: "org-1",
  name: "Block example",
  platform: "apple" as "apple" | "win" | "android",
  matchType: "bundle-id" as "bundle-id" | "process-name" | "msi-product-code" | "android-package",
  matchValue: "com.example.Banned",
  matchKey: "com.example.banned",
  action: "kill-process" as "block-install" | "kill-process" | "delete-app",
  message: "Not allowed",
  notificationEmails: ["security@example.com"],
  enabled: true,
  createdByAccountId: null,
  createdAt: now,
  updatedAt: now,
};

export const rule = (overrides: Partial<typeof ruleBase> = {}) => ({ ...ruleBase, ...overrides });

export const assignmentBase = {
  restrictedSoftwareId: "rule-1",
  organizationId: "org-1",
  targetType: "device" as "device" | "group",
  targetId: "device-1",
  mode: "include" as "include" | "exclude",
  createdAt: now,
};

export const assignment = (overrides: Partial<typeof assignmentBase> = {}) => ({
  ...assignmentBase,
  ...overrides,
});

export const violationBase = {
  id: "violation-1",
  organizationId: "org-1",
  restrictedSoftwareId: "rule-1",
  deviceId: "device-1",
  platform: "apple" as "apple" | "win" | "android",
  action: "kill-process" as "block-install" | "kill-process" | "delete-app",
  matchType: "bundle-id" as "bundle-id" | "process-name" | "msi-product-code" | "android-package",
  matchKey: "com.example.banned",
  matchedBundleId: "com.example.Banned",
  applicationName: "Banned App",
  applicationVersion: "1.0",
  status: "open" as const,
  enforcementState: "pending" as const,
  enforcementDetail: null,
  occurrenceCount: 1,
  firstDetectedAt: now,
  lastDetectedAt: now,
  lastEnforcedAt: null as Date | null,
  resolvedAt: null,
  notifiedAt: null,
  createdAt: now,
  updatedAt: now,
};

export const violation = (overrides: Partial<typeof violationBase> = {}) => ({
  ...violationBase,
  ...overrides,
});

/** A fake database that records the table and rows of every executed select. */
export const makeTrackedDb = (initial: Parameters<typeof makeDb>[0]) => {
  const selects: Array<{ table: string; rows: any[] }> = [];
  const db = makeDb(initial, undefined, (table, rows) => selects.push({ table, rows }));

  return { db, selects };
};
