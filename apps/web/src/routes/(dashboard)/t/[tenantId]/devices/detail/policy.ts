import type { EffectivePolicyResponse } from "@mattrax/enterprise-domain/client";

export const scopeLabel = (scope: string) => {
  if (scope === "direct") return "Direct include";
  if (scope === "group") return "Group include";
  if (scope === "user") return "User include";
  if (scope === "user-group") return "User group include";

  return scope;
};

export const exclusionLabel = (exclusion: {
  scope: string;
  groupName?: string | null;
  userNames?: ReadonlyArray<string>;
  userGroupName?: string | null;
}) => {
  if (exclusion.scope === "direct") return "is excluded directly";

  if (exclusion.scope === "user")
    return `is excluded for ${exclusion.userNames?.join(", ") ?? "a user"}`;

  if (exclusion.scope === "user-group")
    return `is excluded for ${exclusion.userGroupName ?? "a directory group"}`;

  return `is excluded by ${exclusion.groupName ?? "a group"}`;
};

export const audienceNames = (policy: {
  groupNames: ReadonlyArray<string>;
  userNames?: ReadonlyArray<string>;
  userGroupNames?: ReadonlyArray<string>;
}) => [
  ...new Set([...policy.groupNames, ...(policy.userNames ?? []), ...(policy.userGroupNames ?? [])]),
];

export const membershipTone = (kind: "manual" | "dynamic" | "directory" | undefined) =>
  kind === "dynamic" || kind === "directory" ? ("brand" as const) : ("muted" as const);

export const membershipLabel = (kind: "manual" | "dynamic" | "directory" | undefined) => {
  if (kind === "dynamic") return "Dynamic match";
  if (kind === "directory") return "Directory";

  return "Manual";
};

export const membershipDescription = (kind: "manual" | "dynamic" | "directory" | undefined) => {
  if (kind === "dynamic") return "Included by the group's current rules.";
  if (kind === "directory") return "Derived from the linked directory group.";

  return "Assigned directly on this device.";
};

export type EffectivePolicy = EffectivePolicyResponse;
