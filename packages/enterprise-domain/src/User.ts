import { AccountId, DeviceId, GroupId, PolicyId, UserId } from "@mattrax/crypto";
import { Schema } from "effect";
import { DeviceProtocol, DeviceStatus } from "./Device.js";
import { GroupRelation } from "./Group.js";
import { NullableString } from "./Errors.js";

/**
 * A directory person, viewed from the tenant dashboard.
 *
 * Directory users are imported by Entra/SCIM sync (or created manually) and are
 * never dashboard accounts. A user is linked to a device through `device_user`
 * and to policy through `user_group_member` -> `user_group_policy` (and the
 * direct `user_policy` edge), so this module describes the user-scoped view of
 * data the device and policy pages already expose from the other direction.
 */

/** Directory user sources, matching the `user.source` column. */
export const UserSource = Schema.Literals(["entra", "google", "asm", "scim", "manual"]);

export type UserSource = typeof UserSource.Type;

/** Membership source of a directory group, matching `user_group.source`. */
export const UserGroupSource = Schema.Literals(["scim", "graph", "google", "asm", "manual"]);

export type UserGroupSource = typeof UserGroupSource.Type;

/** One row of the tenant's user list. */
export const UserListRow = Schema.Struct({
  id: UserId.schema,
  name: Schema.String,
  email: Schema.String,
  externalId: Schema.optional(NullableString),
  source: UserSource,
  disabled: Schema.Boolean,
  /** True when an SSO identity is bound to this directory person. */
  linked: Schema.Boolean,
  /** Directory groups this person belongs to. */
  groupCount: Schema.Number,
  /**
   * Devices linked to this person. Omitted, rather than zero, when the caller
   * cannot read devices: the count is device data, not directory data.
   */
  deviceCount: Schema.optional(Schema.Number),
});

export type UserListRow = typeof UserListRow.Type;

export const UserListResponse = Schema.Struct({
  rows: Schema.Array(UserListRow),
  /** Directory people in the whole tenant, ignoring the page window. */
  total: Schema.Number,
});

export type UserListResponse = typeof UserListResponse.Type;

/**
 * The light row a paged people picker renders.
 *
 * Counts and SSO-link state belong to the full directory view; an assignment
 * picker only needs a stable id, the name and the identity the operator
 * searches by, so it avoids the grouped count reads the list endpoint runs.
 */
export const DirectoryUserSearchRow = Schema.Struct({
  id: UserId.schema,
  name: Schema.String,
  email: Schema.String,
  externalId: Schema.optional(NullableString),
  source: UserSource,
  disabled: Schema.Boolean,
});

export type DirectoryUserSearchRow = typeof DirectoryUserSearchRow.Type;

export const UserSearchResponse = Schema.Struct({
  users: Schema.Array(DirectoryUserSearchRow),
  total: Schema.Number,
});

export type UserSearchResponse = typeof UserSearchResponse.Type;

/** One directory group in a paged picker, with its member count. */
export const DirectoryGroupSearchRow = Schema.Struct({
  id: GroupId.schema,
  name: Schema.String,
  source: UserGroupSource,
  memberCount: Schema.Number,
});

export type DirectoryGroupSearchRow = typeof DirectoryGroupSearchRow.Type;

export const DirectoryGroupSearchResponse = Schema.Struct({
  groups: Schema.Array(DirectoryGroupSearchRow),
  total: Schema.Number,
});

export type DirectoryGroupSearchResponse = typeof DirectoryGroupSearchResponse.Type;

/** A directory group the user belongs to. */
export const UserGroupRef = Schema.Struct({
  id: GroupId.schema,
  name: Schema.String,
  source: UserGroupSource,
});

export type UserGroupRef = typeof UserGroupRef.Type;

/** A device linked to the user through `device_user`. */
export const UserDeviceRef = Schema.Struct({
  id: DeviceId.schema,
  name: Schema.String,
  proto: DeviceProtocol,
  status: DeviceStatus,
  /** How the link was made: an administrator or directory sync. */
  source: Schema.Literals(["manual", "directory"]),
  linkedAt: Schema.String,
});

export type UserDeviceRef = typeof UserDeviceRef.Type;

/** The Mattrax account this directory person signs in with, once linked. */
export const UserLinkedAccount = Schema.Struct({
  id: AccountId.schema,
  name: Schema.String,
  email: Schema.String,
});

export type UserLinkedAccount = typeof UserLinkedAccount.Type;

/**
 * One policy assignment that scopes to the user, with the grant edges that
 * contribute it.
 *
 * This models assignment scope only. It cannot express which configuration
 * kinds or platforms the policy actually delivers, device-level exclusions, or
 * per-kind priority conflicts; the device page resolves those. It is also
 * deliberately about the *user*: policies assigned to a device group are
 * attributed to the group, not to the person sitting at one of its devices.
 */
export const UserPolicyAssignment = Schema.Struct({
  policyId: PolicyId.schema,
  policyName: Schema.String,
  priority: Schema.Number,
  /** True when the policy is assigned to the user directly. */
  direct: Schema.Boolean,
  /** Directory groups whose assignment includes the policy. */
  groups: Schema.Array(GroupRelation),
  /**
   * Group assignments that exclude the policy but are overridden by a direct
   * assignment. Empty when no group excludes it.
   */
  overriddenExclusions: Schema.Array(GroupRelation),
});

export type UserPolicyAssignment = typeof UserPolicyAssignment.Type;

export const UserDetail = Schema.Struct({
  id: UserId.schema,
  name: Schema.String,
  email: Schema.String,
  /** Apple Account override for Apps & Books; null means use `email`. */
  appleAccount: Schema.optional(NullableString),
  externalId: Schema.optional(NullableString),
  source: UserSource,
  disabled: Schema.Boolean,
  /** True when an SSO identity is bound to this directory person. */
  linked: Schema.Boolean,
  /** The linked account, when one exists and is still readable. */
  linkedAccount: Schema.optional(Schema.NullOr(UserLinkedAccount)),
  /**
   * Provider admin-console page for this person, built by the provider
   * registry. Null/absent for sources without a portable record URL (SCIM or
   * a manually created person).
   */
  externalUrl: Schema.optional(NullableString),
  createdAt: Schema.String,
  updatedAt: Schema.String,
  groups: Schema.Array(UserGroupRef),
  /** Omitted, rather than empty, when the caller cannot read devices. */
  devices: Schema.optional(Schema.Array(UserDeviceRef)),
  /** Omitted, rather than empty, when the caller cannot read policies. */
  policies: Schema.optional(Schema.Array(UserPolicyAssignment)),
});

export type UserDetail = typeof UserDetail.Type;

/**
 * Only the Apple Account is editable here. Names, addresses and membership come
 * from the directory provider, so an operator edit would be overwritten by the
 * next sync; the Apple Account is tenant-owned VPP metadata.
 */
export const PatchUserAppleAccountRequest = Schema.Struct({
  appleAccount: Schema.NullOr(Schema.String),
});

export type PatchUserAppleAccountRequest = typeof PatchUserAppleAccountRequest.Type;

export const PatchUserAppleAccountResponse = Schema.Struct({
  status: Schema.Literal("ok"),
  appleAccount: Schema.NullOr(Schema.String),
});

export type PatchUserAppleAccountResponse = typeof PatchUserAppleAccountResponse.Type;

/**
 * The most directory people one merge can fold into a target.
 *
 * Merging is an operator repair for a person the provider recreated, not a
 * bulk import: a small cap keeps the preview readable and the transaction
 * bounded.
 */
export const USER_MERGE_SOURCE_LIMIT = 10;

/** Why the merge picker offers a directory person as a likely duplicate. */
export const UserMergeCandidateReason = Schema.Literals(["previously-merged", "same-email"]);

export type UserMergeCandidateReason = typeof UserMergeCandidateReason.Type;

/** The directory rows a merge can move, counted per source and in total. */
export const UserMergeCounts = Schema.Struct({
  deviceLinks: Schema.Number,
  groupMemberships: Schema.Number,
  directPolicies: Schema.Number,
  groupExclusions: Schema.Number,
  appleUserChannels: Schema.Number,
});

export type UserMergeCounts = typeof UserMergeCounts.Type;

/** The identity of one directory person, without any tenant-reading extras. */
export const DirectoryUserRef = Schema.Struct({
  id: UserId.schema,
  name: Schema.String,
  email: Schema.String,
  externalId: Schema.optional(NullableString),
  source: UserSource,
  disabled: Schema.Boolean,
  /** True when an SSO identity is bound to this person's external id. */
  linked: Schema.Boolean,
});

export type DirectoryUserRef = typeof DirectoryUserRef.Type;

/** A source of a proposed or completed merge. */
export const DirectoryUserMergeSource = Schema.Struct({
  user: DirectoryUserRef,
  /** Rows that move to the target. */
  counts: UserMergeCounts,
  /** Rows left on the target because the target already had that edge. */
  deduplicated: UserMergeCounts,
});

export type DirectoryUserMergeSource = typeof DirectoryUserMergeSource.Type;

export const PreviewDirectoryUserMergeRequest = Schema.Struct({
  sourceIds: Schema.Array(Schema.String).check(
    Schema.isMinLength(1),
    Schema.isMaxLength(USER_MERGE_SOURCE_LIMIT),
  ),
});

export type PreviewDirectoryUserMergeRequest = typeof PreviewDirectoryUserMergeRequest.Type;

export const MergeDirectoryUsersRequest = Schema.Struct({
  sourceIds: Schema.Array(UserId.schema).check(
    Schema.isMinLength(1),
    Schema.isMaxLength(USER_MERGE_SOURCE_LIMIT),
  ),
  /**
   * Required when a source's non-null directory object id differs from the
   * target's. The caller is confirming that two provider objects describe the
   * same person, which is exactly what an external recreation produces.
   */
  confirmExternalIdMismatch: Schema.optional(Schema.Boolean),
});

export type MergeDirectoryUsersRequest = typeof MergeDirectoryUsersRequest.Type;

/**
 * A dry run of a merge.
 *
 * Counts are per source and in total, so the confirmation can name what moves
 * (device links, group memberships, direct policies, group exclusions and
 * Apple user channels) before a single row is written.
 */
export const DirectoryUserMergePreview = Schema.Struct({
  target: DirectoryUserRef,
  sources: Schema.Array(DirectoryUserMergeSource),
  totals: UserMergeCounts,
  deduplicated: UserMergeCounts,
  /** True when a source's non-null external id differs from the target's. */
  requiresExternalIdConfirmation: Schema.Boolean,
  /** SSO links that stay on their accounts; merging never moves them. */
  ssoIdentitiesRetained: Schema.Number,
  /** Human-readable cautions for the confirmation dialog. */
  warnings: Schema.Array(Schema.String),
});

export type DirectoryUserMergePreview = typeof DirectoryUserMergePreview.Type;

export const DirectoryUserMergeResult = Schema.Struct({
  /**
   * `merged` when rows moved, `unchanged` when a retry found every source
   * already folded into this target in an earlier merge.
   */
  status: Schema.Literals(["merged", "unchanged"]),
  target: DirectoryUserRef,
  sources: Schema.Array(DirectoryUserMergeSource),
  totals: UserMergeCounts,
  deduplicated: UserMergeCounts,
  ssoIdentitiesRetained: Schema.Number,
  /** Requested sources that a prior merge had already removed. */
  alreadyMerged: Schema.Array(UserId.schema),
});

export type DirectoryUserMergeResult = typeof DirectoryUserMergeResult.Type;

/** One entry of the dialog's "likely duplicates" list. */
export const DirectoryUserMergeCandidate = Schema.Struct({
  user: DirectoryUserRef,
  reasons: Schema.Array(UserMergeCandidateReason),
});

export type DirectoryUserMergeCandidate = typeof DirectoryUserMergeCandidate.Type;

export const DirectoryUserMergeCandidatesResponse = Schema.Struct({
  candidates: Schema.Array(DirectoryUserMergeCandidate),
});

export type DirectoryUserMergeCandidatesResponse = typeof DirectoryUserMergeCandidatesResponse.Type;

/** Normalise a directory address for comparison, matching sync's own rules. */
export const directoryEmailKey = (email: string): string => email.trim().toLowerCase();

export type UserMergeCandidateEvidence = {
  readonly targetEmail: string;
  readonly candidateEmail: string;
  readonly candidateExternalId: string | null | undefined;
  /** Provider object ids this target has absorbed in earlier merges. */
  readonly mergedExternalIds: ReadonlySet<string>;
  /** Addresses the absorbed sources reported in earlier merges. */
  readonly mergedEmails: ReadonlySet<string>;
};

/**
 * Why a directory person is a likely duplicate of the target.
 *
 * The strongest evidence is a provider object id or address the target already
 * absorbed: Entra recreates a directory object with a new id, so the row that
 * comes back is the same duplicate the administrator merged away. Equal
 * addresses are also reported, although the tenant's unique index means two
 * live rows can share one only across sources or collations.
 */
export const userMergeCandidateReasons = (
  evidence: UserMergeCandidateEvidence,
): ReadonlyArray<UserMergeCandidateReason> => {
  const email = directoryEmailKey(evidence.candidateEmail);
  const reasons = new Set<UserMergeCandidateReason>();

  if (evidence.candidateExternalId && evidence.mergedExternalIds.has(evidence.candidateExternalId))
    reasons.add("previously-merged");

  if (email === directoryEmailKey(evidence.targetEmail)) reasons.add("same-email");
  else if (evidence.mergedEmails.has(email)) reasons.add("previously-merged");

  return (["previously-merged", "same-email"] as const).filter((reason) => reasons.has(reason));
};

/**
 * Whether the caller must explicitly confirm that the directory objects
 * differ. A null external id carries no object identity to contradict, so it
 * never needs the confirmation on its own.
 */
export const userMergeRequiresExternalIdConfirmation = (input: {
  readonly targetExternalId: string | null | undefined;
  readonly sourceExternalIds: ReadonlyArray<string | null | undefined>;
}): boolean =>
  input.sourceExternalIds.some(
    (externalId) => externalId != null && externalId !== input.targetExternalId,
  );

/**
 * The two user-policy edges, normalised for {@link deriveUserPolicies}.
 *
 * The database rows carry a policy id and a mode; the name and priority come
 * from the joined policy so the derivation needs no second lookup.
 */
export type UserPolicyEdge = {
  readonly policyId: string;
  readonly policyName: string;
  readonly priority: number;
  readonly enabled: boolean;
  readonly mode: "include" | "exclude";
};

export type UserGroupPolicyEdge = UserPolicyEdge & {
  readonly groupId: string;
  readonly groupName: string;
};

/** The id/name pair both the response schema and the derivation use. */
type GroupRef = { readonly id: GroupId; readonly name: string };

const byName = (left: GroupRef, right: GroupRef) =>
  left.name.localeCompare(right.name) || left.id.localeCompare(right.id);

/**
 * Derive the policies assigned to one user, directly or through a directory
 * group.
 *
 * This is assignment scoping, not delivery. The include/exclude precedence is
 * copied from the user-channel rules in `resolveEffectivePolicy`
 * (`@mattrax/mdm-core`); platform and configuration-kind resolution, and the
 * device an assignment eventually reaches, are not modelled here.
 *
 * - A disabled policy is omitted: it contributes nothing while disabled.
 * - A direct exclusion vetoes the policy entirely, even when a group includes
 *   it or the user is also assigned it directly.
 * - A direct inclusion survives a group exclusion.
 * - A group exclusion vetoes the policy for every member of that group, not
 *   only for the group edge that was excluded. A user in group A (include) and
 *   group B (exclude) therefore has no group-sourced assignment unless one is
 *   also made directly.
 *
 * The order of the input rows is irrelevant: groups are de-duplicated by id and
 * the result is sorted by policy name so the panel is stable across refetches.
 */
export const deriveUserPolicies = (input: {
  readonly direct: ReadonlyArray<UserPolicyEdge>;
  readonly groups: ReadonlyArray<UserGroupPolicyEdge>;
}): ReadonlyArray<UserPolicyAssignment> => {
  type Contribution = {
    readonly policyId: string;
    readonly policyName: string;
    readonly priority: number;
    enabled: boolean;
    directInclude: boolean;
    directExclude: boolean;
    readonly groups: Map<string, GroupRef>;
    readonly exclusions: Map<string, GroupRef>;
  };

  const policies = new Map<string, Contribution>();

  const contribution = (edge: UserPolicyEdge): Contribution => {
    const existing = policies.get(edge.policyId);

    if (existing) {
      existing.enabled &&= edge.enabled;

      return existing;
    }

    const created: Contribution = {
      policyId: edge.policyId,
      policyName: edge.policyName,
      priority: edge.priority,
      enabled: edge.enabled,
      directInclude: false,
      directExclude: false,
      groups: new Map(),
      exclusions: new Map(),
    };

    policies.set(edge.policyId, created);

    return created;
  };

  for (const edge of input.direct) {
    const item = contribution(edge);

    if (edge.mode === "exclude") item.directExclude = true;
    else item.directInclude = true;
  }

  for (const edge of input.groups) {
    const item = contribution(edge);
    const group: GroupRef = { id: GroupId.fromParam(edge.groupId), name: edge.groupName };

    if (edge.mode === "exclude") item.exclusions.set(group.id, group);
    else item.groups.set(group.id, group);
  }

  const assignments: UserPolicyAssignment[] = [];

  for (const item of policies.values()) {
    if (!item.enabled || item.directExclude) continue;

    const included = [...item.groups.values()].sort(byName);
    const excluded = [...item.exclusions.values()].sort(byName);

    // Group exclusions are per policy, so a single excluded group removes all
    // group-sourced delivery. Only a direct assignment outranks one.
    if (!item.directInclude && (included.length === 0 || excluded.length > 0)) continue;

    assignments.push({
      policyId: PolicyId.fromParam(item.policyId),
      policyName: item.policyName,
      priority: item.priority,
      direct: item.directInclude,
      groups: included,
      overriddenExclusions: item.directInclude ? excluded : [],
    });
  }

  return assignments.sort(
    (left, right) =>
      left.policyName.localeCompare(right.policyName) ||
      left.policyId.localeCompare(right.policyId),
  );
};
