import { describe, expect, expectTypeOf, it } from "vitest";
import {
  DEVICE_HEALTH_LEVELS,
  DEVICE_PROTOCOLS as DOMAIN_DEVICE_PROTOCOLS,
  DEVICE_STATUSES as DOMAIN_DEVICE_STATUSES,
  SCRIPT_LANGUAGES,
  SCRIPT_RUN_AS,
  WINDOWS_ACTIVATION_STATUSES,
} from "@mattrax/enterprise-domain/client";
import type {
  ApplicationInstallerInput,
  BulkUpdateResult,
  DeviceGroupRelation,
  DeviceHealthLevel,
  InvitationRoleOption,
  RegistrationPayload as DomainRegistrationPayload,
  ScriptLanguage as DomainScriptLanguage,
  ScriptRunAs as DomainScriptRunAs,
  ScopeTagResourceType as DomainScopeTagResourceType,
  WindowsActivationStatus,
} from "@mattrax/enterprise-domain/client";
import type { GroupMembership } from "~/routes/(dashboard)/t/[tenantId]/devices/detail/device-detail-ui";
import type { ScopeTagResourceType } from "~/components/scope-tags/scope-tag-select";
import type { RegistrationPayload } from "./auth";
import type { BulkResult } from "./bulk-members";
import { HEALTH_LEVELS } from "./device-health";
import type { HealthLevel } from "./device-health";
import type { ApplicationInstallerPayload } from "./enterprise";
import type { AdministratorRoleChoice, RoleChoice } from "./role-choice";
import {
  DEVICE_ACTIVATION_FILTERS,
  DEVICE_HEALTH_FILTERS,
  DEVICE_PROTOCOLS,
  DEVICE_STATUSES,
} from "./routes";
import { SCRIPT_LANGUAGE_OPTIONS, SCRIPT_RUN_AS_OPTIONS } from "./script-editor-options";
import type { ScriptLanguage, ScriptRunAs } from "./script-editor-options";

/**
 * The browser-facing aliases and derived views must stay identical to (or
 * explicitly derived from) the domain contract. A re-declared field list or
 * literal union fails here at compile time before it can drift at runtime.
 */
describe("web aliases match the domain contract", () => {
  it("keeps the aliases assignable in both directions", () => {
    expectTypeOf<GroupMembership>().toEqualTypeOf<DeviceGroupRelation>();
    expectTypeOf<BulkResult>().toEqualTypeOf<BulkUpdateResult>();
    expectTypeOf<ApplicationInstallerPayload>().toEqualTypeOf<ApplicationInstallerInput>();
    expectTypeOf<HealthLevel>().toEqualTypeOf<DeviceHealthLevel>();
    expectTypeOf<ScriptLanguage>().toEqualTypeOf<DomainScriptLanguage>();
    expectTypeOf<ScriptRunAs>().toEqualTypeOf<DomainScriptRunAs>();
    expectTypeOf<ScopeTagResourceType>().toEqualTypeOf<DomainScopeTagResourceType>();
    expectTypeOf<RegistrationPayload>().toEqualTypeOf<DomainRegistrationPayload>();
  });

  it("derives the role picker only for its own view fields", () => {
    expectTypeOf<RoleChoice["label"]>().toEqualTypeOf<InvitationRoleOption["label"]>();
    expectTypeOf<RoleChoice["assignable"]>().toEqualTypeOf<InvitationRoleOption["assignable"]>();
    expectTypeOf<AdministratorRoleChoice>().toEqualTypeOf<
      Pick<RoleChoice, "value" | "label" | "assignable" | "blockedReason">
    >();
  });

  it("uses the domain literal tuple for every URL-decoded device value", () => {
    expectTypeOf<
      (typeof DEVICE_ACTIVATION_FILTERS)[number]
    >().toEqualTypeOf<WindowsActivationStatus>();
  });
});

describe("web orderings cover every domain value", () => {
  it("lists every health level exactly once", () => {
    expect([...HEALTH_LEVELS].sort()).toEqual([...DEVICE_HEALTH_LEVELS].sort());
    expect(HEALTH_LEVELS).toHaveLength(DEVICE_HEALTH_LEVELS.length);
  });

  it("includes every activation status in the URL filter", () => {
    expect([...DEVICE_ACTIVATION_FILTERS]).toEqual([...WINDOWS_ACTIVATION_STATUSES]);
  });

  it("adds only the stale pseudo-level to the health filter", () => {
    expect(DEVICE_HEALTH_FILTERS).toEqual([...DEVICE_HEALTH_LEVELS, "stale"]);
  });

  it("offers every script language and run-as mode", () => {
    expect(SCRIPT_LANGUAGE_OPTIONS.map((option) => option.value).sort()).toEqual(
      [...SCRIPT_LANGUAGES].sort(),
    );
    expect(SCRIPT_RUN_AS_OPTIONS.map((option) => option.value).sort()).toEqual(
      [...SCRIPT_RUN_AS].sort(),
    );
  });

  it("keeps the device status and protocol tuples in sync", () => {
    expect([...DEVICE_STATUSES]).toEqual([...DOMAIN_DEVICE_STATUSES]);
    expect([...DEVICE_PROTOCOLS]).toEqual([...DOMAIN_DEVICE_PROTOCOLS]);
  });
});
