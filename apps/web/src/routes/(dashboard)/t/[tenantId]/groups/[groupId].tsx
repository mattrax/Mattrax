import { DeviceId, GroupId } from "@mattrax/crypto";
import { useParams } from "@solidjs/router";
import type { RoutePreloadFuncArgs } from "@solidjs/router";
import { useNavigate } from "~/lib/navigation";
import { useInfiniteQuery, useMutation, useQuery, useQueryClient } from "@tanstack/solid-query";
import { GroupNode } from "@mattrax/enterprise-domain/client";
import { Option, Schema } from "effect";
import { createEffect, createMemo, createSignal, For, onCleanup, Show } from "solid-js";
import { ErrorText, Field, Page, PageHeader, Panel, QueryError } from "~/components/mdm/common";
import TimeHoverCard from "~/components/time-hover-card";
import GroupRuleBuilder from "~/components/mdm/group-rules";
import StaleWriteBanner from "~/components/stale-write-banner";
import { MdmServerTable } from "~/components/mdm/entity-table";
import PagedPicker, {
  createDebouncedSignal,
  createPickerOptionIndex,
  mergePickerOptions,
} from "~/components/mdm/paged-picker";
import { Badge } from "@mattrax/ui";
import { Button } from "@mattrax/ui";
import { Info } from "~/components/ui/app-icons";
import { Input } from "@mattrax/ui";
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from "@mattrax/ui";
import { toast } from "~/components/toast";
import { enterprise } from "~/lib/enterprise/clients";
import { enterpriseKeys } from "~/lib/enterprise/keys";
import type {
  DeviceRow,
  DeviceSearchQuery,
  DynamicGroupKind,
  DynamicGroupRules,
} from "@mattrax/enterprise-domain/client";
import { errorMessage, raisedFailure } from "~/lib/errors";
import { createStaleWriteGuard } from "~/lib/stale-write";
import { handleStaleWriteWithToast } from "~/lib/stale-write-toast";
import {
  optimisticallyPatchItem,
  optimisticallyRemoveRows,
  optimisticallyUpdateList,
} from "~/lib/optimistic";
import { isPolicyEnabled } from "~/lib/policy-delivery";
import {
  groupScopeBlockedDeviceIds,
  groupScopePolicyIsInert,
  groupScopeWinningDeviceIds,
  policyScopeReasonLabel,
  policyScopeStatusLabel,
  policyScopeStatusTone,
} from "~/lib/policy-scope";
import { useCan } from "~/lib/permissions";
import { useUnsavedChanges } from "~/lib/unsaved-changes";
import { preloadPageWithPermissions } from "~/lib/route-preload";
import { queryClient } from "~/lib/query-client";
import { enterpriseQueries } from "~/lib/enterprise/queries";

const decodeGroupNode = Schema.decodeUnknownOption(GroupNode);

/** Directory membership is a mode of its own until a link is saved. */
export const groupMembershipMode = (directoryMode: boolean, kind: DynamicGroupKind) =>
  directoryMode ? ("directory" as const) : kind;

/** Prefer the operator's choice, then the saved link, then the first page. */
export const preferredDirectoryGroupId = (
  current: string | null,
  saved: string | null | undefined,
  first: string | undefined,
) => current ?? saved ?? first ?? null;

/**
 * The header field that links this group to a directory group, or an empty
 * patch when the link did not change. A null value clears the link.
 */
export const directoryLinkPatch = (
  currentId: string | null | undefined,
  directoryMode: boolean,
  nextId: string | null,
): { readonly directoryGroupId?: string | null } => {
  const current = currentId ?? null;

  if (!directoryMode) return current === null ? {} : { directoryGroupId: null };

  return nextId === current ? {} : { directoryGroupId: nextId };
};

const decodeAssignmentMode = Schema.decodeUnknownOption(Schema.Literals(["include", "exclude"]));

/** Header fields a save sends, limited to the ones that actually changed. */
type GroupHeaderPatch = Partial<{
  name: string;
  notes: string | null;
  kind: DynamicGroupKind;
  rules: DynamicGroupRules | null;
  directoryGroupId: string | null;
}>;

const GROUP_DEVICE_PAGE_SIZE = 50;

export const route = {
  preload: (args: RoutePreloadFuncArgs) => {
    const { tenantId, groupId } = args.params;

    if (!tenantId || !groupId) return;

    return preloadPageWithPermissions(args, [
      {
        permission: "groups.read",
        load: () => queryClient.ensureQueryData(enterpriseQueries.item(tenantId, "group", groupId)),
      },
      {
        permission: "groups.read",
        load: () =>
          queryClient.ensureQueryData({
            queryKey: [...enterpriseKeys.item(tenantId, "group", groupId), "preview"],
            queryFn: () => enterprise.previewGroup(tenantId, groupId),
          }),
      },
      {
        permission: "groups.read",
        load: () => queryClient.ensureQueryData(enterpriseQueries.groupScope(tenantId, groupId)),
      },
      {
        permission: "devices.read",
        load: () =>
          queryClient.ensureInfiniteQueryData(
            enterpriseQueries.searchDevices(tenantId, {
              limit: GROUP_DEVICE_PAGE_SIZE,
              offset: 0,
              sort: "name",
              groupId,
            }),
          ),
      },
    ]);
  },
};

/** Read secondary query data only after success so pending async values never throw in component scope. */
function settledQueryData<T>(query: {
  readonly isSuccess: boolean;
  readonly data: T | undefined;
}): T | undefined {
  return query.isSuccess ? query.data : undefined;
}

export default function GroupDetailPage() {
  const params = useParams();
  const navigate = useNavigate();
  const qc = useQueryClient();
  const { can } = useCan();
  const editable = () => can("groups.write");
  const [edit, setEdit] = createSignal(false);
  // Rules saved on an already-dynamic group are part of the page's entrance;
  // only a manual → dynamic switch animates the rule builder into view.
  const [revealRules, setRevealRules] = createSignal(false);

  const group = useQuery(() => ({
    queryKey: enterpriseKeys.item(params.tenantId, "group", params.groupId),
    queryFn: () => enterprise.get(params.tenantId, "group", params.groupId),
  }));

  // Membership is a server-paged device search in both modes: the view is
  // scoped to this group, while edit mode searches the whole tenant so
  // unassigned devices can be added.
  const [deviceSearch, setDeviceSearch] = createSignal("");
  const [deviceTerm, setDeviceTerm] = createSignal("");
  let deviceTimer: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(deviceTimer));
  createEffect(
    () => deviceSearch(),
    (value) => {
      clearTimeout(deviceTimer);
      deviceTimer = setTimeout(() => setDeviceTerm(value.trim()), 200);
    },
  );

  const deviceQuery = (): DeviceSearchQuery => {
    const base = { limit: GROUP_DEVICE_PAGE_SIZE, offset: 0, sort: "name" as const };

    if (edit()) return deviceTerm() ? { ...base, q: deviceTerm() } : base;

    return deviceTerm()
      ? { ...base, groupId: params.groupId, q: deviceTerm() }
      : { ...base, groupId: params.groupId };
  };

  // View and edit switch the underlying set through the query key, so the
  // infinite list starts again at the first page without a separate pager.
  const groupDevices = useInfiniteQuery(() =>
    enterpriseQueries.searchDevices(params.tenantId, deviceQuery()),
  );

  const [policySearch, setPolicySearch] = createSignal("");
  const [directorySearch, setDirectorySearch] = createSignal("");
  const [excludeUserSearch, setExcludeUserSearch] = createSignal("");
  const [childGroupSearch, setChildGroupSearch] = createSignal("");
  const policyTerm = createDebouncedSignal(policySearch);
  const directoryTerm = createDebouncedSignal(directorySearch);
  const excludeUserTerm = createDebouncedSignal(excludeUserSearch);
  const childGroupTerm = createDebouncedSignal(childGroupSearch);

  // Every edit picker loads a bounded, searchable page on demand rather than
  // the tenant's whole collections.
  const excludeUsers = useInfiniteQuery(() => ({
    ...enterpriseQueries.searchUsers(params.tenantId, { q: excludeUserTerm(), limit: 50 }),
    enabled: edit(),
  }));

  const childGroups = useInfiniteQuery(() => ({
    ...enterpriseQueries.searchGroups(params.tenantId, { q: childGroupTerm(), limit: 50 }),
    enabled: edit(),
  }));

  const preview = useQuery(() => ({
    queryKey: [...enterpriseKeys.item(params.tenantId, "group", params.groupId), "preview"],
    queryFn: () => enterprise.previewGroup(params.tenantId, params.groupId),
  }));

  const scope = useQuery(() => enterpriseQueries.groupScope(params.tenantId, params.groupId));

  const row = () => Option.getOrUndefined(decodeGroupNode(settledQueryData(group)));
  const guard = createStaleWriteGuard(() => row()?.updatedAt);

  /** Begin editing against the version currently shown. */
  const startEdit = () => {
    guard.acceptLatest();
    setEdit(true);
  };

  /** Discard the draft for the version the server has now. */
  const reloadLatest = async () => {
    await group.refetch();
    guard.acceptLatest();
    setEdit(false);
  };

  // A read-only role never enters the edit state, even if it was opened before
  // a role change landed.
  createEffect(
    () => editable(),
    (writable) => {
      if (!writable) setEdit(false);
    },
  );

  // The full tenant list is only needed while editing, because the picker must
  // offer unassigned devices too.
  const deviceRows = () =>
    (groupDevices.isSuccess ? groupDevices.data.pages : []).flatMap((page) => page.devices);
  const deviceTotal = () =>
    (groupDevices.isSuccess ? groupDevices.data.pages.at(-1)?.total : undefined) ?? 0;

  const [deleteOpen, setDeleteOpen] = createSignal(false);
  const [deleteConfirm, setDeleteConfirm] = createSignal("");
  const [tab, setTab] = createSignal<"overview" | "devices" | "policies">("overview");
  const [name, setName] = createSignal("");
  const [notes, setNotes] = createSignal("");
  const [kind, setKind] = createSignal<DynamicGroupKind>("manual");
  const [directoryGroupId, setDirectoryGroupId] = createSignal<string | null>(null);
  const [directoryMode, setDirectoryMode] = createSignal(false);
  const [directoryAutoSelect, setDirectoryAutoSelect] = createSignal(false);
  const [rules, setRules] = createSignal<DynamicGroupRules>({ version: 1 });
  const [deviceIds, setDeviceIds] = createSignal<Set<string>>(new Set());
  const [policyModes, setPolicyModes] = createSignal<Map<string, "include" | "exclude">>(new Map());
  const [seeded, setSeeded] = createSignal(false);
  // Nested groups and exclusions are saved through the same members endpoint.
  const [childGroupIds, setChildGroupIds] = createSignal<Set<string>>(new Set());
  const [excludedDeviceIds, setExcludedDeviceIds] = createSignal<Set<string>>(new Set());
  const [excludedUserIds, setExcludedUserIds] = createSignal<Set<string>>(new Set());
  const [excludeDeviceChoice, setExcludeDeviceChoice] = createSignal("");

  /** Only explicit manual rows are the editable selection; derived rows are not. */
  const savedManualDeviceIds = () =>
    new Set(
      (row()?.devices ?? [])
        .filter((device) => (device.source ?? "manual") === "manual")
        .map((device) => device.id),
    );

  const savedChildGroupIds = () => new Set((row()?.childGroups ?? []).map((group) => group.id));

  const savedExcludedDeviceIds = () =>
    new Set(
      (row()?.exclusions ?? []).filter((item) => item.kind === "device").map((item) => item.id),
    );

  const savedExcludedUserIds = () =>
    new Set(
      (row()?.exclusions ?? []).filter((item) => item.kind === "user").map((item) => item.id),
    );

  createEffect(
    () => ({ row: row(), edit: edit() }),
    ({ row, edit }) => {
      if (row && !edit) {
        setName(row.name);
        setNotes(row.notes ?? "");
        setKind(row.kind ?? "manual");
        setDirectoryGroupId(row.directoryGroupId ?? null);
        setDirectoryMode(Boolean(row.directoryGroupId));
        setDirectoryAutoSelect(false);
        setRules(row.rules ?? { version: 1 });
        setDeviceIds(savedManualDeviceIds());
        setChildGroupIds(savedChildGroupIds());
        setExcludedDeviceIds(savedExcludedDeviceIds());
        setExcludedUserIds(savedExcludedUserIds());
        setPolicyModes(
          new Map(
            (row.policies ?? []).map((policy) => [policy.id, policy.mode ?? ("include" as const)]),
          ),
        );
        setSeeded(true);
      }
    },
  );

  const policySignature = (policies: ReadonlyArray<{ id: string; mode?: string }>) =>
    policies
      .map((policy) => `${policy.id}:${policy.mode ?? "include"}`)
      .sort()
      .join(",");

  const currentPolicySignature = () =>
    [...policyModes()]
      .map(([id, mode]) => `${id}:${mode}`)
      .sort()
      .join(",");

  const kindChanged = () => kind() !== (row()?.kind ?? "manual");

  const membershipMode = () => groupMembershipMode(directoryMode(), kind());

  const policies = useInfiniteQuery(() => ({
    ...enterpriseQueries.searchPolicies(params.tenantId, { q: policyTerm(), limit: 50 }),
    enabled: tab() === "policies",
  }));

  const directoryGroups = useInfiniteQuery(() => ({
    ...enterpriseQueries.searchDirectoryGroups(params.tenantId, {
      q: directoryTerm(),
      limit: 50,
    }),
    enabled: edit() && membershipMode() === "directory",
  }));

  // The dynamic-rule picker is a native select and cannot page, so it gets one
  // bounded page of tenant groups.
  const allGroups = useInfiniteQuery(() => ({
    ...enterpriseQueries.searchGroups(params.tenantId, { limit: 200 }),
    enabled: kind() === "dynamic",
  }));

  // Picking directory membership opens the picker and selects the first loaded
  // group unless the operator already chose one. Without this the select would
  // fall back to manual membership and the query would never load.
  createEffect(
    () => ({
      auto: directoryAutoSelect(),
      group: directoryGroups.isSuccess ? directoryGroups.data.pages[0]?.groups[0] : undefined,
    }),
    ({ auto, group }) => {
      if (!auto || !group) return;

      setDirectoryGroupId((current) =>
        preferredDirectoryGroupId(current ?? null, row()?.directoryGroupId, group.id),
      );
      setDirectoryAutoSelect(false);
    },
  );

  const policyOptions = createMemo(() =>
    (policies.isSuccess ? policies.data.pages : []).flatMap((page) =>
      page.policies.map((policy) => ({
        id: policy.id,
        name: policy.name,
        detail: `priority ${policy.priority ?? 0}`,
        badge: isPolicyEnabled(policy) ? undefined : "disabled",
      })),
    ),
  );
  const directoryGroupOptions = createMemo(() =>
    (directoryGroups.isSuccess ? directoryGroups.data.pages : []).flatMap((page) =>
      page.groups.map((group) => ({
        id: group.id,
        name: group.name,
        detail: `${group.memberCount} member${group.memberCount === 1 ? "" : "s"}`,
        badge: group.source,
      })),
    ),
  );
  const excludeUserOptions = createMemo(() =>
    (excludeUsers.isSuccess ? excludeUsers.data.pages : []).flatMap((page) =>
      page.users.map((user) => ({
        id: user.id,
        name: user.name,
        detail: user.email,
        badge: user.source,
      })),
    ),
  );
  const childGroupOptions = createMemo(() =>
    (childGroups.isSuccess ? childGroups.data.pages : []).flatMap((page) =>
      page.groups.map((group) => ({
        id: group.id,
        name: group.name,
        detail:
          (group.devicesCount ?? 0) < 0
            ? "Rule-based"
            : `${group.devicesCount ?? 0} device${(group.devicesCount ?? 0) === 1 ? "" : "s"}`,
        badge: group.kind,
      })),
    ),
  );

  const policyIndex = createPickerOptionIndex();
  const directoryIndex = createPickerOptionIndex();
  const excludeUserIndex = createPickerOptionIndex();
  createEffect(
    () => policyOptions(),
    (options) => {
      policyIndex.remember(options);
    },
  );
  createEffect(
    () => directoryGroupOptions(),
    (options) => {
      directoryIndex.remember(options);
    },
  );
  createEffect(
    () => excludeUserOptions(),
    (options) => {
      excludeUserIndex.remember(options);
    },
  );

  // Rows already saved on the group stay visible even when the current page or
  // search no longer includes them.
  createEffect(
    () => row(),
    (value) => {
      if (!value) return;
      policyIndex.remember(
        (value.policies ?? []).map((policy) => ({
          id: policy.id,
          name: policy.name,
          detail: `priority ${policy.priority ?? 0}`,
          badge: undefined,
        })),
      );
      if (value.directoryGroup)
        directoryIndex.remember([{ id: value.directoryGroup.id, name: value.directoryGroup.name }]);
      excludeUserIndex.remember(
        (value.exclusions ?? []).flatMap((exclusion) =>
          exclusion.kind === "user"
            ? [{ id: exclusion.id, name: exclusion.name, detail: exclusion.email ?? undefined }]
            : [],
        ),
      );
    },
  );

  const policyPickerOptions = createMemo(() =>
    mergePickerOptions(policyOptions(), new Set(policyModes().keys()), policyIndex.known()),
  );
  const directoryPickerOptions = createMemo(() =>
    mergePickerOptions(
      directoryGroupOptions(),
      new Set(directoryGroupId() ? [directoryGroupId()!] : []),
      directoryIndex.known(),
    ),
  );
  const excludeUserPickerOptions = createMemo(() =>
    mergePickerOptions(excludeUserOptions(), excludedUserIds(), excludeUserIndex.known()),
  );
  const childGroupPickerOptions = createMemo(() =>
    childGroupOptions().filter(
      (group) => group.id !== params.groupId && !childGroupIds().has(group.id),
    ),
  );
  /**
   * A mode switch changes which rows the server keeps. Re-seed the editable
   * selection so stale manual ticks are not shown as if they survived.
   */
  const resetDeviceSelection = (next: "manual" | "dynamic" | "directory") => {
    setDeviceIds(next === "manual" ? savedManualDeviceIds() : new Set<string>());
  };

  const directoryChanged = () => (directoryGroupId() ?? null) !== (row()?.directoryGroupId ?? null);

  const rulesChanged = () =>
    JSON.stringify(rules()) !== JSON.stringify(row()?.rules ?? { version: 1 });

  const sameIds = (left: Iterable<string>, right: Iterable<string>) =>
    [...left].sort().join("\u0000") === [...right].sort().join("\u0000");

  const dirty = createMemo(
    () =>
      seeded() &&
      row() &&
      (name() !== row()!.name ||
        notes() !== (row()!.notes ?? "") ||
        kindChanged() ||
        directoryChanged() ||
        rulesChanged() ||
        (membershipMode() === "manual" && !sameIds(deviceIds(), savedManualDeviceIds())) ||
        !sameIds(childGroupIds(), savedChildGroupIds()) ||
        !sameIds(excludedDeviceIds(), savedExcludedDeviceIds()) ||
        !sameIds(excludedUserIds(), savedExcludedUserIds()) ||
        currentPolicySignature() !== policySignature(row()!.policies ?? [])),
  );

  const unsaved = useUnsavedChanges(() => edit() && Boolean(dirty()), {
    title: "Discard group changes?",
    description: "This group has membership or metadata edits that have not been saved.",
  });

  const invalidate = async () => {
    await Promise.all([
      qc.invalidateQueries({
        queryKey: enterpriseKeys.item(params.tenantId, "group", params.groupId),
      }),
      qc.invalidateQueries({ queryKey: enterpriseKeys.list(params.tenantId, "group") }),
      qc.invalidateQueries({
        queryKey: enterpriseKeys.deviceGroupScopeDirectory(params.tenantId),
      }),
      qc.invalidateQueries({
        queryKey: [...enterpriseKeys.item(params.tenantId, "group", params.groupId), "preview"],
      }),
      qc.invalidateQueries({
        queryKey: enterpriseKeys.groupScope(params.tenantId, params.groupId),
      }),
    ]);
  };

  /** Patch the group header and its list row in one snapshot. */
  const patchGroup = async (patch: Partial<GroupNode>) => {
    const restores = await Promise.all([
      optimisticallyPatchItem(qc, params.tenantId!, "group", params.groupId!, patch),
      optimisticallyUpdateList(qc, params.tenantId!, "group", (rows) =>
        rows.map((row) => (row.id === params.groupId ? { ...row, ...patch } : row)),
      ),
    ]);

    return () => restores.forEach((restore) => restore());
  };

  const save = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: async () => {
      // Derived rows (dynamic, directory, nested) are not manual membership and
      // must never be sent as an unassign.
      const oldDevices: string[] = [...savedManualDeviceIds()];

      const oldPolicies = new Map<string, "include" | "exclude">(
        (row()?.policies ?? []).map((policy) => [policy.id, policy.mode ?? "include"]),
      );

      const oldChildGroups: string[] = [...savedChildGroupIds()];
      const oldExcludedDevices = [...savedExcludedDeviceIds()];
      const oldExcludedUsers = [...savedExcludedUserIds()];

      const nextDevices = membershipMode() === "manual" ? [...deviceIds()] : oldDevices;
      const nextPolicies = policyModes();
      const nextChildGroups = [...childGroupIds()];
      const nextExcludedDevices = [...excludedDeviceIds()];
      const nextExcludedUsers = [...excludedUserIds()];

      // Send only the header fields that changed. A notes-only save is
      // metadata, so it must not carry kind/rules/directory and make the
      // server re-derive this group's membership.
      const header: GroupHeaderPatch = {};

      if (name() !== row()?.name) header.name = name();
      if (notes() !== (row()?.notes ?? "")) header.notes = notes() || null;
      if (kindChanged()) {
        header.kind = kind();
        header.rules = kind() === "dynamic" ? rules() : null;
      } else if (rulesChanged()) {
        header.rules = kind() === "dynamic" ? rules() : null;
      }
      const link = directoryLinkPatch(row()?.directoryGroupId, directoryMode(), directoryGroupId());

      if (link.directoryGroupId !== undefined) header.directoryGroupId = link.directoryGroupId;

      const membershipPatch = {
        assign: {
          devices: nextDevices.filter((id) => !oldDevices.includes(id)),
          policies: [...nextPolicies].flatMap(([id, mode]) =>
            oldPolicies.get(id) === mode ? [] : [{ id, mode }],
          ),
          childGroups: nextChildGroups.filter((id) => !oldChildGroups.includes(id)),
        },
        unassign: {
          devices: oldDevices.filter((id) => !nextDevices.includes(id)),
          policies: [...oldPolicies.keys()].filter((id) => !nextPolicies.has(id)),
          childGroups: oldChildGroups.filter((id) => !nextChildGroups.includes(id)),
        },
        exclude: {
          devices: nextExcludedDevices.filter((id) => !oldExcludedDevices.includes(id)),
          users: nextExcludedUsers.filter((id) => !oldExcludedUsers.includes(id)),
        },
        unexclude: {
          devices: oldExcludedDevices.filter((id) => !nextExcludedDevices.includes(id)),
          users: oldExcludedUsers.filter((id) => !nextExcludedUsers.includes(id)),
        },
      };

      // A metadata-only save must not send an empty membership patch: the
      // request recomputes every affected device's policy.
      const membershipChanged =
        membershipPatch.assign.devices.length > 0 ||
        membershipPatch.assign.policies.length > 0 ||
        membershipPatch.assign.childGroups.length > 0 ||
        membershipPatch.unassign.devices.length > 0 ||
        membershipPatch.unassign.policies.length > 0 ||
        membershipPatch.unassign.childGroups.length > 0 ||
        membershipPatch.exclude.devices.length > 0 ||
        membershipPatch.exclude.users.length > 0 ||
        membershipPatch.unexclude.devices.length > 0 ||
        membershipPatch.unexclude.users.length > 0;

      // One request applies the header and membership in one transaction; a
      // metadata-only save still omits the empty membership patch so the
      // server does not recompute every affected device's policy.
      if (Object.keys(header).length > 0 || membershipChanged)
        await enterprise.saveGroup(params.tenantId, params.groupId, {
          ...header,
          ...(membershipChanged ? { membership: membershipPatch } : {}),
          expectedUpdatedAt: guard.expectedUpdatedAt(),
        });
    },
    onMutate: async () => {
      const nextDevices = membershipMode() === "manual" ? deviceIds() : undefined;

      const nextPolicies = policyModes();

      const linkedDirectoryId = directoryGroupId();
      const linkedDirectory = linkedDirectoryId
        ? {
            id: GroupId.fromParam(linkedDirectoryId),
            name:
              directoryIndex.known().get(linkedDirectoryId)?.name ??
              row()?.directoryGroup?.name ??
              linkedDirectoryId,
          }
        : null;

      const restore = await patchGroup({
        name: name(),
        notes: notes() || null,
        kind: kind(),
        rules: kind() === "dynamic" ? rules() : null,
        directoryGroupId: linkedDirectoryId ? GroupId.fromParam(linkedDirectoryId) : null,
        directoryGroup: linkedDirectory
          ? { id: linkedDirectory.id, name: linkedDirectory.name }
          : null,
        ...(nextDevices
          ? {
              devicesCount: nextDevices.size,
              policiesCount: nextPolicies.size,
            }
          : { policiesCount: nextPolicies.size }),
      });

      // Stay in edit mode until the save succeeds: leaving it on submit lets
      // a refetch reseed the form and discard membership edits on failure.
      return { restore };
    },
    onSuccess: () => {
      guard.markSaved();
      setEdit(false);
      toast.success("Group saved");
      void invalidate();
    },
    onError: (error, _payload, context) => {
      context?.restore();

      if (handleStaleWriteWithToast(error, { reload: invalidate })) {
        // Stay in edit mode with every draft value intact. The banner offers
        // a reload or an explicit overwrite.
        guard.markConflict();
        setEdit(true);

        return;
      }

      toast.error("Could not save the group", {
        description: errorMessage(raisedFailure(error), "Try again in a moment."),
      });
    },
  }));

  const sync = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () => enterprise.syncGroups(params.tenantId, [params.groupId!]),
    onSuccess: () => {
      toast.success("Group sync requested");
      void invalidate();
    },
    onError: (error) =>
      toast.error("Could not request a group sync", {
        description: errorMessage(raisedFailure(error), "Try again in a moment."),
      }),
  }));

  const dup = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () => enterprise.duplicateGroup(params.tenantId, params.groupId),
    onSuccess: ({ id }) => {
      navigate(`/t/${params.tenantId}/groups/${id}`);
      void qc.invalidateQueries({ queryKey: enterpriseKeys.list(params.tenantId, "group") });
      void qc.invalidateQueries({
        queryKey: enterpriseKeys.deviceGroupScopeDirectory(params.tenantId),
      });
    },
  }));

  const del = useMutation(() => ({
    meta: { inlineError: true },
    mutationFn: () =>
      enterprise.deleteGroups(params.tenantId, params.groupId ? [params.groupId] : []),
    onMutate: async () => {
      const restore = await optimisticallyRemoveRows(
        qc,
        params.tenantId!,
        "group",
        params.groupId ? [params.groupId] : [],
      );

      navigate(`/t/${params.tenantId}/groups`);

      return { restore };
    },
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: enterpriseKeys.list(params.tenantId, "group") });
      void qc.invalidateQueries({
        queryKey: enterpriseKeys.deviceGroupScopeDirectory(params.tenantId),
      });
    },
    onError: (error, _payload, context) => {
      context?.restore();
      toast.error("Could not delete the group", {
        description: errorMessage(raisedFailure(error), "Try again in a moment."),
      });
    },
  }));

  const setPolicyMode = (id: string, mode: "include" | "exclude" | "") => {
    if (!edit()) return;
    const next = new Map(policyModes());

    if (mode) next.set(id, mode);
    else next.delete(id);
    setPolicyModes(next);
  };

  /** MdmTable's checkbox column mirrors the include set, not a bulk selection. */
  const setDeviceSelection = (ids: ReadonlySet<string>) => {
    if (!edit()) return;
    // Exclusions win over manual membership, so an excluded device cannot be
    // ticked as a member; the server would reject the write.
    setDeviceIds(new Set([...ids].filter((id) => !excludedDeviceIds().has(id))));
  };

  const addAllShownDevices = () => {
    if (!edit()) return;
    const next = new Set(deviceIds());

    for (const device of deviceRows()) if (!excludedDeviceIds().has(device.id)) next.add(device.id);
    setDeviceIds(next);
  };

  const shownPolicies = () => policyOptions();

  const addAllShownPolicies = () => {
    if (!edit()) return;
    const next = new Map(policyModes());

    for (const policy of shownPolicies()) next.set(policy.id, "include");
    setPolicyModes(next);
  };

  /** Child groups that are not this group and not already nested here. */
  const childGroupChoices = () => childGroupPickerOptions();

  const addChildGroup = (value: string) => {
    if (!edit() || !value) return;
    setChildGroupIds(new Set([...childGroupIds(), value]));
  };

  const removeChildGroup = (id: string) => {
    if (!edit()) return;
    const next = new Set(childGroupIds());

    next.delete(id);
    setChildGroupIds(next);
  };

  /**
   * Any device on the current page that is not already excluded. Members are
   * included: excluding a current member is the common case, and choosing it
   * clears the pending membership tick.
   */
  const excludeDeviceChoices = () =>
    deviceRows().filter((device) => !excludedDeviceIds().has(device.id));

  const excludeUserChoices = () =>
    excludeUserPickerOptions().filter((user) => !excludedUserIds().has(user.id));

  const addExcludedDevice = () => {
    if (!edit()) return;
    const value = excludeDeviceChoice();

    if (!value) return;
    // An exclusion always wins: drop it from the pending membership as well.
    const members = new Set(deviceIds());

    members.delete(value);
    setDeviceIds(members);
    setExcludedDeviceIds(new Set([...excludedDeviceIds(), value]));
    setExcludeDeviceChoice("");
  };

  const addExcludedUser = (value: string) => {
    if (!edit() || !value) return;
    setExcludedUserIds(new Set([...excludedUserIds(), value]));
  };

  const removeExcludedDevice = (id: string) => {
    if (!edit()) return;
    const next = new Set(excludedDeviceIds());

    next.delete(id);
    setExcludedDeviceIds(next);
  };

  const removeExcludedUser = (id: string) => {
    if (!edit()) return;
    const next = new Set(excludedUserIds());

    next.delete(id);
    setExcludedUserIds(next);
  };

  /** Membership source per device for the table's Source column. */
  const membershipByDevice = () =>
    new Map((row()?.devices ?? []).map((device) => [device.id, device]));

  // The materialised membership is authoritative: it includes inherited
  // devices, which the live rule preview deliberately does not.
  const memberCount = () =>
    row()?.devices?.length ??
    (row()?.kind === "dynamic" ? (settledQueryData(preview)?.count ?? "…") : 0);
  const policyCount = () => row()?.policies?.length ?? 0;

  return (
    <Page wide>
      {unsaved.prompt}
      <QueryError error={group.error} onRetry={() => void group.refetch()} />

      <Show when={guard.conflict()}>
        <StaleWriteBanner
          reloading={group.isFetching}
          onReload={() => void reloadLatest()}
          onKeepMine={() => guard.acceptLatest()}
        />
      </Show>

      <PageHeader
        title={row()?.name ?? "Group"}
        description={
          dirty() ? "Group has unsaved changes" : "Manage group metadata and assignments."
        }
        actions={
          <Show when={editable()}>
            <>
              <Button
                variant="outline"
                disabled={
                  save.isPending ||
                  !seeded() ||
                  (membershipMode() === "directory" && !directoryGroupId())
                }
                onClick={() => (edit() ? (dirty() ? save.mutate() : setEdit(false)) : startEdit())}
              >
                {!edit() ? "Edit" : dirty() ? "Save" : "Done"}
              </Button>
              <Show when={row()?.kind === "dynamic"}>
                <Button variant="outline" onClick={() => sync.mutate()} disabled={sync.isPending}>
                  {sync.isPending ? "Syncing…" : "Sync"}
                </Button>
              </Show>
              <Button variant="outline" onClick={() => dup.mutate()} disabled={dup.isPending}>
                Duplicate
              </Button>
              <Button
                variant="destructive"
                onClick={() => setDeleteOpen(true)}
                disabled={del.isPending}
              >
                Delete
              </Button>
            </>
          </Show>
        }
      />

      <ErrorText error={sync.error} />

      <div class="flex flex-col gap-2.5 rounded-lg border border-border bg-surface px-3.5 py-2.5 sm:flex-row sm:items-center sm:justify-between">
        <Show when={row()}>
          {/* The summary is the badge/count strip only; the view switch beside it
              is navigation, so keep it out of the summary's test contract. */}
          <div data-testid="group-summary" class="flex flex-wrap items-center gap-x-4 gap-y-2">
            <Show when={row()!.kind === "dynamic"}>
              <Badge>Dynamic</Badge>
            </Show>
            <Show when={row()!.directoryGroupId}>
              <Badge>Directory</Badge>
            </Show>
            <Show when={row()!.kind === "manual" && !row()!.directoryGroupId}>
              <Badge variant="secondary">Manual</Badge>
            </Show>
            <Show when={(row()!.childGroups?.length ?? 0) > 0}>
              <Badge variant="outline">
                {row()!.childGroups!.length} nested group
                {row()!.childGroups!.length === 1 ? "" : "s"}
              </Badge>
            </Show>
            <Show when={(row()!.exclusions?.length ?? 0) > 0}>
              <Badge variant="subtle">
                {row()!.exclusions!.length} exclusion
                {row()!.exclusions!.length === 1 ? "" : "s"}
              </Badge>
            </Show>
            <span class="flex items-baseline gap-1.5">
              <span class="text-sm font-semibold tabular-nums leading-none text-foreground">
                {memberCount()}
              </span>
              <span class="text-xs font-medium uppercase tracking-widest text-muted-foreground">
                {memberCount() === 1 ? "device" : "devices"}
              </span>
            </span>
            <span class="flex items-baseline gap-1.5">
              <span class="text-sm font-semibold tabular-nums leading-none text-foreground">
                {policyCount()}
              </span>
              <span class="text-xs font-medium uppercase tracking-widest text-muted-foreground">
                {policyCount() === 1 ? "policy" : "policies"}
              </span>
            </span>
            <Show when={row()!.kind === "dynamic" && row()!.lastEvaluatedAt}>
              <span class="text-xs text-muted-foreground">
                Evaluated{" "}
                <TimeHoverCard
                  label="Last evaluated"
                  value={row()!.lastEvaluatedAt}
                  display="local"
                  class="inline w-auto"
                />
              </span>
            </Show>
          </div>
        </Show>
        <div class="inline-flex w-fit items-center gap-0.5 rounded-lg border border-border bg-surface p-0.5 capitalize">
          <For each={["overview", "devices", "policies"] as const}>
            {(item) => (
              <Button
                size="sm"
                variant={tab() === item ? "secondary" : "ghost"}
                onClick={() => setTab(item)}
              >
                {item}
              </Button>
            )}
          </For>
        </div>
      </div>

      <Show when={tab() === "overview"}>
        <div class="grid items-start gap-5 xl:grid-cols-12">
          <Panel
            class="xl:col-span-8"
            title="Group details"
            description="Name, notes and the membership source for this target."
          >
            <form
              class="space-y-4"
              onSubmit={(e) => {
                e.preventDefault();
                save.mutate();
              }}
            >
              <div class="grid gap-4 sm:grid-cols-2">
                <Field label="Name">
                  <Input
                    disabled={!edit()}
                    value={name()}
                    onInput={(e) => setName(e.currentTarget.value)}
                  />
                </Field>
                <Field label="Membership">
                  <select
                    disabled={!edit()}
                    class="h-8 rounded-lg px-2.5 pr-8 text-sm outline-none transition-colors focus-visible:ring-2 focus-visible:ring-ring/30 disabled:opacity-70"
                    value={membershipMode()}
                    onChange={(e) => {
                      const value = Option.getOrUndefined(
                        Schema.decodeUnknownOption(
                          Schema.Literals(["manual", "dynamic", "directory"]),
                        )(e.currentTarget.value),
                      );

                      if (value === "dynamic") {
                        setDirectoryMode(false);
                        setDirectoryAutoSelect(false);
                        setDirectoryGroupId(null);
                        resetDeviceSelection("dynamic");

                        if (kind() !== "dynamic") setRevealRules(true);
                        setKind("dynamic");
                      } else if (value === "directory") {
                        setKind("manual");
                        setDirectoryMode(true);
                        setDirectoryAutoSelect(true);
                        resetDeviceSelection("directory");
                      } else if (value === "manual") {
                        setDirectoryMode(false);
                        setDirectoryAutoSelect(false);
                        setDirectoryGroupId(null);
                        resetDeviceSelection("manual");
                        setKind("manual");
                      }
                    }}
                  >
                    <option value="manual">Manual — choose devices</option>
                    <option value="dynamic">Dynamic — match device rules</option>
                    <option value="directory">
                      Linked directory group — follow IdP membership
                    </option>
                  </select>
                </Field>
              </div>
              <Show when={membershipMode() === "directory"}>
                <Field
                  label="Directory group"
                  hint="Membership follows the group's active people and their linked devices."
                >
                  <PagedPicker
                    options={directoryPickerOptions()}
                    total={directoryGroups.data?.pages.at(-1)?.total}
                    search={directorySearch()}
                    onSearch={setDirectorySearch}
                    label="Search directory groups"
                    placeholder="Search directory groups…"
                    loading={directoryGroups.isPending}
                    fetching={directoryGroups.isFetching}
                    error={directoryGroupOptions().length === 0 ? directoryGroups.error : undefined}
                    onRetry={() => void directoryGroups.refetch()}
                    hasMore={directoryGroups.hasNextPage}
                    loadingMore={directoryGroups.isFetchingNextPage}
                    loadMoreError={directoryGroups.isFetchNextPageError}
                    onLoadMore={() => {
                      if (directoryGroups.hasNextPage && !directoryGroups.isFetchingNextPage)
                        void directoryGroups.fetchNextPage().catch(() => {});
                    }}
                    viewportHeight={160}
                    rowHeight={32}
                    empty={
                      <p class="px-2.5 py-3 text-xs text-muted-foreground">
                        No directory groups match that search.
                      </p>
                    }
                    emptyIdle={
                      <p class="px-2.5 py-3 text-xs text-muted-foreground">
                        No directory groups synced yet.
                      </p>
                    }
                  >
                    {(option) => (
                      <label class="flex cursor-pointer items-center gap-2 px-2.5 text-xs disabled:opacity-70">
                        <Input
                          type="radio"
                          name="group-directory-link"
                          class="size-3.5"
                          disabled={!edit()}
                          checked={directoryGroupId() === option.id}
                          onChange={() => setDirectoryGroupId(option.id)}
                        />
                        <span class="min-w-0 flex-1 truncate">{option.name}</span>
                        <span class="shrink-0 text-xs text-muted-foreground">{option.detail}</span>
                      </label>
                    )}
                  </PagedPicker>
                </Field>
                <p class="rounded-lg border border-border bg-surface px-3 py-2 text-xs leading-relaxed text-muted-foreground">
                  Device membership is read-only: each active member contributes the devices linked
                  to them. Recomputes run after directory sync, a device-user change, or an explicit
                  group sync. Policies and applications assigned to this group apply as usual.
                  Linking replaces any manual membership this group had; unlinking leaves it empty.
                </p>
              </Show>
              <Field label="Notes">
                <textarea
                  disabled={!edit()}
                  class="min-h-24 rounded-lg border border-input bg-transparent px-3 py-2 text-sm outline-none transition-colors placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-2 focus-visible:ring-ring/30 disabled:opacity-70"
                  value={notes()}
                  onInput={(e) => setNotes(e.currentTarget.value)}
                />
              </Field>
              <Show when={kind() === "dynamic"}>
                <div
                  class={`rounded-lg border border-border bg-surface p-3 ${
                    revealRules()
                      ? "animate-in motion-reduce:animate-none fade-in-0 slide-in-from-top-1 duration-150 ease-swift"
                      : ""
                  }`}
                >
                  <GroupRuleBuilder
                    rules={rules()}
                    onChange={setRules}
                    disabled={!edit()}
                    groups={(allGroups.isSuccess ? allGroups.data.pages[0]?.groups : []) ?? []}
                    groupId={params.groupId}
                  />
                  <Show when={(allGroups.data?.pages[0]?.total ?? 0) > 200}>
                    <p class="mt-2 text-xs text-muted-foreground">
                      The group picker offers the first 200 groups. Use the group's id in an
                      advanced condition for a larger tenant.
                    </p>
                  </Show>
                </div>
              </Show>
              <ErrorText error={save.error || dup.error || del.error} />
            </form>
          </Panel>
          <Show
            when={kind() === "dynamic"}
            fallback={
              <Panel
                title="Assignments"
                description="Where this group's membership and policy scope live."
              >
                <div class="divide-y divide-border text-xs">
                  <div class="flex items-center justify-between gap-3 py-2.5 first:pt-0 last:pb-0">
                    <div class="min-w-0">
                      <p class="font-medium text-foreground">Devices</p>
                      <p class="mt-0.5 text-xs text-muted-foreground">
                        {membershipMode() === "directory"
                          ? `${row()?.devices?.length ?? 0} derived from directory membership`
                          : `${row()?.devices?.length ?? 0} assigned manually`}
                      </p>
                    </div>
                    <Button size="sm" variant="outline" onClick={() => setTab("devices")}>
                      Manage
                    </Button>
                  </div>
                  <div class="flex items-center justify-between gap-3 py-2.5 first:pt-0 last:pb-0">
                    <div class="min-w-0">
                      <p class="font-medium text-foreground">Policies</p>
                      <p class="mt-0.5 text-xs text-muted-foreground">
                        {row()?.policies?.length ?? 0} included or excluded
                      </p>
                    </div>
                    <Button size="sm" variant="outline" onClick={() => setTab("policies")}>
                      Manage
                    </Button>
                  </div>
                </div>
              </Panel>
            }
          >
            <Panel
              title="Live match preview"
              description="Devices matching the saved rules. Manual members are not included unless they also match."
            >
              <div class="space-y-3">
                <p class="text-2xl font-semibold leading-none tracking-tight text-foreground">
                  {settledQueryData(preview)?.count ?? "…"}
                </p>
                <Show when={settledQueryData(preview)?.problem}>
                  {(problem) => (
                    <div class="rounded-lg border border-border bg-surface px-3 py-2 text-xs leading-relaxed text-muted-foreground">
                      <p class="font-medium text-foreground">This group is not being evaluated</p>
                      <p class="mt-0.5">{problem()}</p>
                      <p class="mt-1">
                        Existing members are kept unchanged. Break the reference loop, or remove the
                        missing group, then save.
                      </p>
                    </div>
                  )}
                </Show>
                <Show when={(settledQueryData(preview)?.references?.length ?? 0) > 0}>
                  <div class="space-y-1">
                    <p class="text-xs font-medium text-muted-foreground">Referenced groups</p>
                    <For each={settledQueryData(preview)?.references ?? []}>
                      {(reference) => (
                        <div class="flex items-start justify-between gap-3 rounded-md border border-border bg-surface px-2.5 py-1.5">
                          <div class="min-w-0">
                            <a
                              class="block truncate text-xs text-foreground hover:underline"
                              href={`/t/${params.tenantId}/groups/${reference.id}`}
                            >
                              {reference.name}
                            </a>
                            <Show when={reference.problem}>
                              {(problem) => (
                                <p class="mt-0.5 text-xs leading-snug text-muted-foreground">
                                  {problem()}
                                </p>
                              )}
                            </Show>
                          </div>
                          <span class="shrink-0 text-xs tabular-nums text-muted-foreground">
                            {reference.count} {reference.count === 1 ? "device" : "devices"}
                          </span>
                        </div>
                      )}
                    </For>
                  </div>
                </Show>
                <Show
                  when={
                    settledQueryData(preview)?.count === 0 && !settledQueryData(preview)?.problem
                  }
                >
                  <p class="text-xs text-muted-foreground">No devices match these rules yet.</p>
                </Show>
                <QueryError error={preview.error} onRetry={() => void preview.refetch()} />
                <Show when={(settledQueryData(preview)?.devices.length ?? 0) > 0}>
                  <div class="max-h-64 space-y-0.5 overflow-auto">
                    <For each={settledQueryData(preview)?.devices.slice(0, 25) ?? []}>
                      {(device) => (
                        <a
                          class="block truncate rounded-md px-2 py-1.5 text-xs text-foreground transition-colors duration-150 ease-swift hover:bg-hover"
                          href={`/t/${params.tenantId}/devices/${device.id}`}
                        >
                          {device.name}
                        </a>
                      )}
                    </For>
                  </div>
                </Show>
                <Show when={(settledQueryData(preview)?.devices.length ?? 0) > 25}>
                  <p class="text-xs text-muted-foreground">
                    Showing the first 25 matches. Refresh after saving to recompute membership.
                  </p>
                </Show>
              </div>
            </Panel>
          </Show>

          <Panel
            title="Nested groups"
            description="Every device in a child group is also a member here. Membership is a transitive union; a device is never counted twice."
            actions={
              <Show when={(row()?.childGroups?.length ?? 0) > 0}>
                <Badge variant="outline" data-numeric>
                  {row()!.childGroups!.length}
                </Badge>
              </Show>
            }
          >
            <div class="space-y-3">
              <Show
                when={(row()?.childGroups?.length ?? 0) > 0}
                fallback={
                  <p class="text-xs text-muted-foreground">
                    This group has no child groups. Nesting a group includes all of its members,
                    including members it inherits from its own children.
                  </p>
                }
              >
                <div class="divide-y divide-border/60">
                  <For each={row()?.childGroups ?? []}>
                    {(child) => (
                      <div class="flex items-center justify-between gap-3 py-2 first:pt-0 last:pb-0">
                        <span class="flex min-w-0 items-center gap-2">
                          <a
                            class="truncate text-xs font-medium text-foreground hover:underline"
                            href={`/t/${params.tenantId}/groups/${child.id}`}
                          >
                            {child.name}
                          </a>
                          <Badge variant="subtle">{child.kind ?? "manual"}</Badge>
                        </span>
                        <span class="flex shrink-0 items-center gap-2 text-xs tabular-nums text-muted-foreground">
                          {child.devicesCount ?? 0} device
                          {(child.devicesCount ?? 0) === 1 ? "" : "s"}
                          <Show when={edit()}>
                            <Button
                              size="xs"
                              variant="ghost"
                              onClick={() => removeChildGroup(child.id)}
                            >
                              Remove
                            </Button>
                          </Show>
                        </span>
                      </div>
                    )}
                  </For>
                </div>
              </Show>
              <Show when={edit()}>
                <PagedPicker
                  options={childGroupChoices()}
                  total={childGroups.data?.pages.at(-1)?.total}
                  search={childGroupSearch()}
                  onSearch={setChildGroupSearch}
                  label="Search groups to nest"
                  placeholder="Search groups…"
                  loading={childGroups.isPending}
                  fetching={childGroups.isFetching}
                  error={childGroupOptions().length === 0 ? childGroups.error : undefined}
                  onRetry={() => void childGroups.refetch()}
                  hasMore={childGroups.hasNextPage}
                  loadingMore={childGroups.isFetchingNextPage}
                  loadMoreError={childGroups.isFetchNextPageError}
                  onLoadMore={() => {
                    if (childGroups.hasNextPage && !childGroups.isFetchingNextPage)
                      void childGroups.fetchNextPage().catch(() => {});
                  }}
                  viewportHeight={176}
                  rowHeight={32}
                  empty={
                    <p class="px-2.5 py-3 text-xs text-muted-foreground">
                      No groups match that search.
                    </p>
                  }
                  emptyIdle={
                    <p class="px-2.5 py-3 text-xs text-muted-foreground">No groups yet.</p>
                  }
                >
                  {(option) => (
                    <div class="flex items-center gap-2 px-2.5 text-xs">
                      <span class="min-w-0 flex-1 truncate">{option.name}</span>
                      <span class="shrink-0 text-xs text-muted-foreground">{option.detail}</span>
                      <Button size="xs" variant="outline" onClick={() => addChildGroup(option.id)}>
                        Add
                      </Button>
                    </div>
                  )}
                </PagedPicker>
                <p class="text-xs text-muted-foreground">
                  A group cannot contain itself, directly or through another group, and chains are
                  limited to eight levels. Removing a child immediately removes the devices only it
                  contributed.
                </p>
              </Show>
            </div>
          </Panel>

          <Panel
            class="xl:col-span-2"
            title="Computed scope"
            description="Policies this group carries and the member devices each one actually wins on."
            actions={
              <Show when={settledQueryData(scope)}>
                {(data) => (
                  <Badge variant="outline" data-numeric>
                    {data().memberCount} member device{data().memberCount === 1 ? "" : "s"}
                  </Badge>
                )}
              </Show>
            }
          >
            <Show
              when={settledQueryData(scope)}
              fallback={
                <Show
                  when={scope.isError}
                  fallback={<p class="text-xs text-muted-foreground">Loading scope…</p>}
                >
                  <QueryError error={scope.error} onRetry={() => void scope.refetch()} />
                </Show>
              }
            >
              {(data) => (
                <div class="space-y-3">
                  <Show
                    when={data().policies.length > 0}
                    fallback={
                      <p class="rounded-lg border border-dashed border-border bg-muted/20 px-4 py-5 text-xs text-muted-foreground">
                        This group carries no policies. Assign one from the Policies tab to see what
                        its membership receives.
                      </p>
                    }
                  >
                    <div class="space-y-3">
                      <For each={data().policies}>
                        {(policy) => {
                          const winning = () => groupScopeWinningDeviceIds(policy);
                          const blocked = () => groupScopeBlockedDeviceIds(policy);

                          return (
                            <div class="overflow-hidden rounded-lg border border-border">
                              <div class="flex flex-wrap items-center justify-between gap-2 bg-muted/20 px-3 py-2.5">
                                <a
                                  class="min-w-0 truncate text-xs font-medium text-foreground hover:underline"
                                  href={`/t/${params.tenantId}/policies/${policy.policyId}`}
                                >
                                  {policy.policyName}
                                </a>
                                <span class="flex flex-wrap items-center gap-1.5">
                                  <Badge
                                    variant={policy.mode === "exclude" ? "subtle" : "secondary"}
                                  >
                                    {policy.mode === "exclude" ? "Excluded" : "Included"}
                                  </Badge>
                                  <Show
                                    when={policy.mode !== "exclude"}
                                    fallback={
                                      <Badge variant="subtle" data-numeric>
                                        Blocks {blocked().length} of {data().memberCount}
                                      </Badge>
                                    }
                                  >
                                    <Badge
                                      variant={
                                        groupScopePolicyIsInert(policy) ? "warning" : "success"
                                      }
                                      data-numeric
                                    >
                                      Wins on {winning().length} of {data().memberCount}
                                    </Badge>
                                  </Show>
                                </span>
                              </div>
                              <Show
                                when={policy.devices.length > 0}
                                fallback={
                                  <p class="px-3 py-2.5 text-xs text-muted-foreground">
                                    No member device is in this policy's assignment graph.
                                  </p>
                                }
                              >
                                <div class="divide-y divide-border/60">
                                  <For each={policy.devices.slice(0, 8)}>
                                    {(entry) => (
                                      <div class="flex flex-wrap items-center justify-between gap-2 px-3 py-2 text-xs">
                                        <span class="flex min-w-0 items-center gap-2">
                                          <a
                                            class="truncate font-medium text-foreground hover:underline"
                                            href={`/t/${params.tenantId}/devices/${entry.deviceId}`}
                                          >
                                            {entry.deviceName}
                                          </a>
                                          <Show when={entry.channel === "user"}>
                                            <span class="truncate text-xs text-muted-foreground">
                                              ({entry.userName})
                                            </span>
                                          </Show>
                                        </span>
                                        <span class="flex min-w-0 flex-wrap items-center justify-end gap-2">
                                          <span class="truncate text-xs text-muted-foreground">
                                            {policyScopeReasonLabel(entry)}
                                          </span>
                                          <Badge variant={policyScopeStatusTone(entry)}>
                                            {policyScopeStatusLabel(entry)}
                                          </Badge>
                                        </span>
                                      </div>
                                    )}
                                  </For>
                                </div>
                                <Show when={policy.devices.length > 8}>
                                  <p class="border-t border-border px-3 py-2 text-xs text-muted-foreground">
                                    +{policy.devices.length - 8} more entries. Open the policy's
                                    Scope panel for the full list.
                                  </p>
                                </Show>
                              </Show>
                            </div>
                          );
                        }}
                      </For>
                    </div>
                  </Show>
                  <Show when={data().truncated}>
                    <p class="text-xs text-muted-foreground">
                      The member list is capped. Open a policy's Scope panel for its bounded device
                      list.
                    </p>
                  </Show>
                </div>
              )}
            </Show>
          </Panel>
        </div>
      </Show>

      <Show when={tab() === "devices"}>
        <Show
          when={kind() !== "dynamic"}
          fallback={
            <div class="space-y-5">
              <div class="flex items-start gap-2.5 rounded-lg border border-border bg-surface p-3.5 text-xs text-foreground">
                <Info class="mt-px size-4 shrink-0" />
                <div class="min-w-0">
                  <p class="font-medium text-foreground">Dynamic membership</p>
                  <p class="mt-1 leading-relaxed text-muted-foreground">
                    Devices are added to this group automatically when they match the rules. Manual
                    device assignment is disabled; switch to a manual group to choose devices
                    explicitly. Manually added exceptions are preserved by recomputes but are not
                    listed here.
                  </p>
                </div>
              </div>
              <QueryError error={preview.error} onRetry={() => void preview.refetch()} />
              <Panel flush title="Matched devices" description="Current rule evaluation result.">
                <Show
                  when={(settledQueryData(preview)?.devices.length ?? 0) > 0}
                  fallback={
                    <div class="px-4 py-10 text-center sm:px-5">
                      <p class="text-xs font-medium text-foreground">
                        No devices match the current rules
                      </p>
                      <p class="mx-auto mt-1 max-w-sm text-xs text-muted-foreground">
                        Adjust the rule conditions in Overview, then save to re-evaluate membership.
                      </p>
                    </div>
                  }
                >
                  <div class="overflow-x-auto">
                    <table class="w-full text-xs">
                      <thead class="border-b border-border bg-surface text-left text-xs font-medium uppercase tracking-widest text-muted-foreground">
                        <tr>
                          <th class="px-4 py-2.5">Matched device</th>
                          <th class="px-4 py-2.5">Source</th>
                        </tr>
                      </thead>
                      <tbody class="divide-y divide-border">
                        <For each={settledQueryData(preview)?.devices ?? []}>
                          {(device) => (
                            <tr class="transition-colors duration-150 ease-swift hover:bg-hover">
                              <td class="px-4 py-2.5">
                                <a
                                  class="font-medium text-foreground hover:underline"
                                  href={`/t/${params.tenantId}/devices/${device.id}`}
                                >
                                  {device.name}
                                </a>
                              </td>
                              <td class="px-4 py-2.5 text-xs text-muted-foreground">Rule match</td>
                            </tr>
                          )}
                        </For>
                      </tbody>
                    </table>
                  </div>
                </Show>
              </Panel>
              <Show when={(row()?.childGroups?.length ?? 0) > 0}>
                <Panel
                  flush
                  title="Inherited devices"
                  description="Members inherited from child groups. They receive this group's policies but stay in the child group."
                >
                  <Show
                    when={(row()?.devices ?? []).some((device) => device.source === "nested")}
                    fallback={
                      <p class="px-4 py-6 text-xs text-muted-foreground">
                        The child groups have no members yet.
                      </p>
                    }
                  >
                    <div class="divide-y divide-border">
                      <For
                        each={(row()?.devices ?? []).filter((device) => device.source === "nested")}
                      >
                        {(device) => (
                          <div class="flex flex-wrap items-center justify-between gap-2 px-4 py-2.5">
                            <a
                              class="font-medium text-foreground hover:underline"
                              href={`/t/${params.tenantId}/devices/${device.id}`}
                            >
                              {device.name}
                            </a>
                            <span class="text-xs text-muted-foreground">
                              via{" "}
                              {(device.inheritedFrom ?? []).map((group) => group.name).join(", ")}
                            </span>
                          </div>
                        )}
                      </For>
                    </div>
                  </Show>
                </Panel>
              </Show>
            </div>
          }
        >
          <div class="space-y-5">
            <Panel
              flush
              title="Devices in this group"
              description={
                membershipMode() === "directory"
                  ? "Derived from the linked directory group. Link devices to directory users on each device to change membership."
                  : edit()
                    ? "Tick a device to add it to this group, untick to remove it. Remember to save your changes."
                    : "Manual membership for this group. Use Edit to change the assigned devices."
              }
            >
              <div class="p-3">
                <MdmServerTable<DeviceRow>
                  rows={deviceRows()}
                  selectable={membershipMode() === "manual" && editable() && edit()}
                  selectedIds={deviceIds}
                  onSelectedChange={setDeviceSelection}
                  loading={groupDevices.isPending}
                  isFetching={groupDevices.isFetching}
                  onRefresh={() => void groupDevices.refetch()}
                  pageToken={groupDevices.data?.pages.length ?? 0}
                  onLoadMore={() => {
                    if (groupDevices.hasNextPage && !groupDevices.isFetchingNextPage)
                      void groupDevices.fetchNextPage().catch(() => {});
                  }}
                  hasMore={groupDevices.hasNextPage}
                  isLoadingMore={groupDevices.isFetchingNextPage}
                  loadMoreError={groupDevices.isFetchNextPageError}
                  error={deviceRows().length === 0 ? groupDevices.error : undefined}
                  total={deviceTotal()}
                  caption="Devices in this group"
                  storageKey="group-devices"
                  rowHref={(device) => `/t/${params.tenantId}/devices/${device.id}`}
                  searchValue={deviceSearch()}
                  onSearchChange={setDeviceSearch}
                  searchPlaceholder="Search name, serial, asset tag…"
                  toolbar={
                    <Show when={membershipMode() === "manual" && edit()}>
                      <div class="flex flex-wrap items-center justify-between gap-2">
                        <p class="text-xs text-muted-foreground">
                          {deviceIds().size} device{deviceIds().size === 1 ? "" : "s"} selected in
                          this group.
                        </p>
                        <Button
                          size="xs"
                          variant="outline"
                          disabled={deviceRows().length === 0}
                          onClick={addAllShownDevices}
                        >
                          Add all shown ({deviceRows().length})
                        </Button>
                      </div>
                    </Show>
                  }
                  empty={
                    <div class="flex min-h-40 flex-col items-center justify-center px-4 py-8 text-center">
                      <p class="text-xs font-medium text-foreground">
                        {deviceTerm()
                          ? `No devices match “${deviceTerm()}”`
                          : edit()
                            ? "No devices enrolled yet"
                            : "No devices assigned"}
                      </p>
                      <p class="mx-auto mt-1 max-w-sm text-xs leading-relaxed text-muted-foreground">
                        {deviceTerm()
                          ? "Search matches the device name, serial number and asset tag."
                          : edit()
                            ? "Enroll a device, then return here to add it to this group."
                            : "Use Edit to choose from the tenant's enrolled devices and add them to this group."}
                      </p>
                    </div>
                  }
                  columns={[
                    {
                      id: "name",
                      header: "Name",
                      search: (device) => device.name,
                      cell: (device) => (
                        <a
                          class="font-medium text-foreground hover:underline"
                          href={`/t/${params.tenantId}/devices/${device.id}`}
                        >
                          {device.name}
                        </a>
                      ),
                    },
                    {
                      id: "serial",
                      header: "Serial",
                      search: (device) => device.serial,
                      cell: (device) => device.serial ?? "Unknown",
                    },
                    {
                      id: "assetTag",
                      header: "Asset tag",
                      search: (device) => device.assetTag,
                      cell: (device) => device.assetTag ?? "—",
                    },
                    {
                      id: "source",
                      header: "Membership",
                      cell: (device) => {
                        const membership = membershipByDevice().get(DeviceId.fromParam(device.id));
                        const source = membership?.source ?? "manual";

                        if (source === "nested")
                          return (
                            <span class="inline-flex min-w-0 items-center gap-1.5 text-xs text-muted-foreground">
                              <Badge variant="subtle">Inherited</Badge>
                              <span class="truncate">
                                {(membership?.inheritedFrom ?? [])
                                  .map((group) => group.name)
                                  .join(", ") || "child group"}
                              </span>
                            </span>
                          );

                        return (
                          <span class="text-xs capitalize text-muted-foreground">{source}</span>
                        );
                      },
                    },
                    {
                      id: "lastSeen",
                      header: "Last seen",
                      cell: (device) => (
                        <TimeHoverCard
                          label="Last seen"
                          value={device.lastSeenAt}
                          display="utc"
                          focusable={false}
                          class="w-auto whitespace-nowrap text-xs"
                        />
                      ),
                    },
                  ]}
                />
              </div>
            </Panel>
          </div>
        </Show>

        <Panel
          class="mt-5"
          title="Exclusions"
          description="Explicit exclusions always win over manual membership, rule matches and inherited membership."
        >
          <div class="space-y-4">
            <div>
              <p class="mb-2 text-xs font-medium uppercase tracking-widest text-muted-foreground">
                Excluded devices
              </p>
              <Show
                when={(row()?.exclusions ?? []).some((item) => item.kind === "device")}
                fallback={<p class="text-xs text-muted-foreground">No devices are excluded.</p>}
              >
                <div class="divide-y divide-border/60">
                  <For each={(row()?.exclusions ?? []).filter((item) => item.kind === "device")}>
                    {(exclusion) => (
                      <div class="flex items-center justify-between gap-3 py-2 first:pt-0">
                        <a
                          class="min-w-0 truncate text-xs font-medium text-foreground hover:underline"
                          href={`/t/${params.tenantId}/devices/${exclusion.id}`}
                        >
                          {exclusion.name}
                        </a>
                        <Show when={edit()}>
                          <Button
                            size="xs"
                            variant="ghost"
                            onClick={() => removeExcludedDevice(exclusion.id)}
                          >
                            Remove
                          </Button>
                        </Show>
                      </div>
                    )}
                  </For>
                </div>
              </Show>
              <Show when={edit()}>
                <div class="mt-2 flex flex-wrap items-center gap-2">
                  <select
                    class="h-8 min-w-0 flex-1 rounded-lg px-2.5 pr-8 text-sm outline-none transition-colors focus-visible:ring-2 focus-visible:ring-ring/30"
                    value={excludeDeviceChoice()}
                    aria-label="Exclude a device"
                    onChange={(event) => setExcludeDeviceChoice(event.currentTarget.value)}
                  >
                    <option value="">Choose a device on this page to exclude…</option>
                    <For each={excludeDeviceChoices()}>
                      {(device) => <option value={device.id}>{device.name}</option>}
                    </For>
                  </select>
                  <Button
                    size="sm"
                    variant="outline"
                    disabled={!excludeDeviceChoice()}
                    onClick={addExcludedDevice}
                  >
                    Exclude device
                  </Button>
                </div>
              </Show>
              <p class="mt-1.5 text-xs leading-relaxed text-muted-foreground">
                Excluding a device removes every way it is a member of this group, including
                inherited membership. Its other groups and direct policy assignments still apply.
              </p>
            </div>

            <div class="border-t border-border pt-4">
              <p class="mb-2 text-xs font-medium uppercase tracking-widest text-muted-foreground">
                Excluded people
              </p>
              <Show
                when={(row()?.exclusions ?? []).some((item) => item.kind === "user")}
                fallback={<p class="text-xs text-muted-foreground">No people are excluded.</p>}
              >
                <div class="divide-y divide-border/60">
                  <For each={(row()?.exclusions ?? []).filter((item) => item.kind === "user")}>
                    {(exclusion) => (
                      <div class="flex items-center justify-between gap-3 py-2 first:pt-0">
                        <span class="min-w-0">
                          <span class="block truncate text-xs font-medium text-foreground">
                            {exclusion.name}
                          </span>
                          <Show when={exclusion.email}>
                            <span class="block truncate text-xs text-muted-foreground">
                              {exclusion.email}
                            </span>
                          </Show>
                        </span>
                        <Show when={edit()}>
                          <Button
                            size="xs"
                            variant="ghost"
                            onClick={() => removeExcludedUser(exclusion.id)}
                          >
                            Remove
                          </Button>
                        </Show>
                      </div>
                    )}
                  </For>
                </div>
              </Show>
              <Show when={edit()}>
                <div class="mt-2">
                  <PagedPicker
                    options={excludeUserChoices()}
                    total={excludeUsers.data?.pages.at(-1)?.total}
                    search={excludeUserSearch()}
                    onSearch={setExcludeUserSearch}
                    label="Search directory people to exclude"
                    placeholder="Search directory people…"
                    loading={excludeUsers.isPending}
                    fetching={excludeUsers.isFetching}
                    error={excludeUserOptions().length === 0 ? excludeUsers.error : undefined}
                    onRetry={() => void excludeUsers.refetch()}
                    hasMore={excludeUsers.hasNextPage}
                    loadingMore={excludeUsers.isFetchingNextPage}
                    loadMoreError={excludeUsers.isFetchNextPageError}
                    onLoadMore={() => {
                      if (excludeUsers.hasNextPage && !excludeUsers.isFetchingNextPage)
                        void excludeUsers.fetchNextPage().catch(() => {});
                    }}
                    viewportHeight={176}
                    rowHeight={32}
                    empty={
                      <p class="px-2.5 py-3 text-xs text-muted-foreground">
                        No directory people match that search.
                      </p>
                    }
                    emptyIdle={
                      <p class="px-2.5 py-3 text-xs text-muted-foreground">
                        No directory people synced yet.
                      </p>
                    }
                  >
                    {(option) => (
                      <div class="flex items-center gap-2 px-2.5 text-xs">
                        <span class="min-w-0 flex-1 truncate">
                          {option.name} <span class="text-muted-foreground">({option.detail})</span>
                        </span>
                        <Button
                          size="xs"
                          variant="outline"
                          onClick={() => addExcludedUser(option.id)}
                        >
                          Exclude
                        </Button>
                      </div>
                    )}
                  </PagedPicker>
                </div>
              </Show>
              <p class="mt-1.5 text-xs leading-relaxed text-muted-foreground">
                Excluding a person stops this group's user-scoped settings from reaching their Apple
                user channel and, when this group follows a directory group, stops their devices
                being added through that membership. A device that is also a member through another
                person, a rule, a manual assignment or a child group stays in the group and keeps
                device-scoped policy — remove the device explicitly to take it out entirely.
              </p>
            </div>
          </div>
        </Panel>
      </Show>

      <Show when={tab() === "policies"}>
        <div class="space-y-5">
          <div class="flex items-start gap-2.5 rounded-lg border border-border bg-surface p-3.5 text-xs text-foreground">
            <Info class="mt-px size-4 shrink-0" />
            <div class="min-w-0">
              <p class="font-medium text-foreground">Policy precedence</p>
              <p class="mt-1 leading-relaxed text-muted-foreground">
                Group includes deliver a policy to every member. A group exclude vetoes that policy
                for all groups; a direct device include can still override it. Highest policy
                priority wins when two included policies provide the same configuration kind.
              </p>
            </div>
          </div>
          <Panel
            flush
            title="Policy assignments"
            description="Include delivers the policy to members; exclude removes it for this group."
          >
            <div class="p-3">
              <PagedPicker
                options={policyPickerOptions()}
                pinnedInteractive={false}
                total={policies.data?.pages.at(-1)?.total}
                search={policySearch()}
                onSearch={setPolicySearch}
                label="Search policies"
                placeholder="Search policies by name or notes…"
                loading={policies.isPending}
                fetching={policies.isFetching}
                error={policyOptions().length === 0 ? policies.error : undefined}
                onRetry={() => void policies.refetch()}
                hasMore={policies.hasNextPage}
                loadingMore={policies.isFetchingNextPage}
                loadMoreError={policies.isFetchNextPageError}
                onLoadMore={() => {
                  if (policies.hasNextPage && !policies.isFetchingNextPage)
                    void policies.fetchNextPage().catch(() => {});
                }}
                viewportHeight={420}
                rowHeight={38}
                empty={
                  <div class="flex min-h-40 flex-col items-center justify-center px-4 py-8 text-center">
                    <p class="text-xs font-medium text-foreground">No policies match</p>
                    <p class="mx-auto mt-1 max-w-sm text-xs leading-relaxed text-muted-foreground">
                      Create a policy first, then return here to include or exclude it for this
                      group's members.
                    </p>
                  </div>
                }
                emptyIdle={
                  <p class="px-2.5 py-3 text-xs text-muted-foreground">No policies yet.</p>
                }
                footer={
                  <Show when={edit()}>
                    <div class="flex flex-wrap items-center justify-between gap-2">
                      <p class="text-xs text-muted-foreground">
                        {policyModes().size} polic{policyModes().size === 1 ? "y" : "ies"} assigned.
                      </p>
                      <Button
                        size="xs"
                        variant="outline"
                        disabled={shownPolicies().length === 0}
                        onClick={addAllShownPolicies}
                      >
                        Include all shown ({shownPolicies().length})
                      </Button>
                    </div>
                  </Show>
                }
              >
                {(option) => (
                  <div class="flex items-center gap-2 px-2.5 text-xs">
                    <a
                      class="min-w-0 flex-1 truncate font-medium text-foreground hover:underline"
                      href={`/t/${params.tenantId}/policies/${option.id}`}
                    >
                      {option.name}
                    </a>
                    <Show when={option.badge}>
                      <Badge variant="outline" class="shrink-0">
                        {option.badge}
                      </Badge>
                    </Show>
                    <span class="shrink-0 text-xs tabular-nums text-muted-foreground">
                      {option.detail}
                    </span>
                    <select
                      class="h-7 shrink-0 rounded-md px-2 pr-7 text-xs disabled:opacity-50"
                      aria-label={`Assignment mode for ${option.name}`}
                      disabled={!edit() || !editable()}
                      value={policyModes().get(option.id) ?? ""}
                      onChange={(event) =>
                        setPolicyMode(
                          option.id,
                          Option.getOrUndefined(decodeAssignmentMode(event.currentTarget.value)) ??
                            "",
                        )
                      }
                    >
                      <option value="" selected={!policyModes().get(option.id)}>
                        Not assigned
                      </option>
                      <option value="include" selected={policyModes().get(option.id) === "include"}>
                        Include
                      </option>
                      <option value="exclude" selected={policyModes().get(option.id) === "exclude"}>
                        Exclude
                      </option>
                    </select>
                  </div>
                )}
              </PagedPicker>
            </div>
          </Panel>
        </div>
      </Show>

      <Dialog
        open={deleteOpen()}
        onOpenChange={(open) => {
          if (!open) setDeleteConfirm("");
          setDeleteOpen(open);
        }}
      >
        <DialogContent class="max-w-md">
          <DialogHeader>
            <DialogTitle>Delete {row()?.name ?? "group"}?</DialogTitle>
          </DialogHeader>
          <p class="text-sm text-muted-foreground">
            Devices keep their other group memberships. Type{" "}
            <span class="font-mono font-medium">{row()?.name}</span> to confirm.
          </p>
          <Input value={deleteConfirm()} onInput={(e) => setDeleteConfirm(e.currentTarget.value)} />
          <ErrorText error={del.error} />
          <DialogFooter>
            <Button variant="outline" onClick={() => setDeleteOpen(false)}>
              Cancel
            </Button>
            <Button
              variant="destructive"
              disabled={deleteConfirm() !== row()?.name || del.isPending}
              onClick={() => del.mutate()}
            >
              Delete group
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </Page>
  );
}
