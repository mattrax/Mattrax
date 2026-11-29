import { Button, Checkbox } from "@mattrax/ui";
import { For, Show } from "solid-js";
import EntityHoverCard from "~/components/entity-hover-card";
import { ScopeTagBadges } from "~/components/scope-tags/scope-tag-select";
import Chip from "~/components/settings/status-chip";
import { isBuiltInOwnerUser } from "~/lib/administrator-permissions";
import type { TenantAccount } from "~/lib/enterprise";
import { initials } from "~/lib/names";
import { cn } from "~/lib/utils";

export type AdministratorRoleChoice = {
  readonly value: string;
  readonly label: string;
  readonly assignable: boolean;
  readonly blockedReason: string | null;
};

/**
 * One administrator row. The page owns mutations and role choices; this keeps
 * the permission-dependent controls and breakpoints in one renderable unit.
 */
export default function AdministratorRow(props: {
  account: TenantAccount;
  tenantId: string;
  selfAccountId: string | undefined;
  selected: boolean;
  canWrite: boolean;
  isOwner: boolean;
  canChangeRole: boolean;
  canManageScopeTags: boolean;
  canTransferOwnership: boolean;
  roleChoices: ReadonlyArray<AdministratorRoleChoice>;
  roleValue: string;
  changeRolePending: boolean;
  removePending: boolean;
  onSelectedChange: (selected: boolean) => void;
  onRoleChange: (role: string) => void;
  onRemove: () => void;
  onScopeTags: () => void;
  onTransferOwnership: () => void;
}) {
  const isSelf = () => props.account.accountId === props.selfAccountId;
  const targetIsOwner = () => isBuiltInOwnerUser(props.account);
  const ownerLocked = () => targetIsOwner() && !props.isOwner;
  const showRoleActions = () => !isSelf() && props.canWrite;

  const selectionTitle = () =>
    isSelf()
      ? "You can't change your own role here"
      : ownerLocked()
        ? "Only a tenant owner can change the owner role"
        : undefined;

  return (
    <li
      class={cn(
        "flex flex-col gap-3 px-4 py-3 sm:flex-row sm:items-center sm:justify-between sm:px-5",
        props.selected && "bg-surface",
      )}
    >
      <div class="flex min-w-0 flex-1 items-start gap-3 sm:items-center">
        <Show when={props.canWrite}>
          <Checkbox
            class="mt-1 shrink-0 sm:mt-0"
            checked={props.selected}
            onCheckedChange={(checked) => props.onSelectedChange(checked === true)}
            disabled={!props.canChangeRole}
            title={selectionTitle()}
            aria-label={`Select ${props.account.name} (${props.account.email})`}
          />
        </Show>
        <EntityHoverCard
          preview={{ kind: "user", account: props.account }}
          class="flex min-w-0 items-center gap-3"
        >
          <span
            class="flex size-7 shrink-0 items-center justify-center rounded-full bg-hover text-xs font-semibold text-foreground ring-1 ring-inset ring-border"
            aria-hidden="true"
          >
            {initials(props.account.name)}
          </span>
          <div class="min-w-0">
            <strong class="block truncate text-xs font-medium text-foreground">
              {props.account.name}
            </strong>
            <span class="block truncate text-xs text-muted-foreground">{props.account.email}</span>
            <span class="mt-0.5 block truncate text-xs text-muted-foreground">
              {props.account.roleName ?? props.account.role}
            </span>
          </div>
        </EntityHoverCard>
      </div>
      <div class="flex shrink-0 flex-wrap items-center gap-2">
        <div class="flex flex-col items-end gap-1">
          <ScopeTagBadges tenantId={props.tenantId} tagIds={props.account.scopeTagIds ?? []} />
          <Show when={props.canManageScopeTags}>
            <Button
              type="button"
              size="sm"
              variant="outline"
              class="min-h-8"
              onClick={props.onScopeTags}
            >
              Scope tags
            </Button>
          </Show>
        </div>
        <Show when={props.canTransferOwnership}>
          <Button
            size="sm"
            variant="outline"
            class="min-h-8"
            aria-label={`Make ${props.account.name} (${props.account.email}) the owner`}
            title="Ask this administrator to take over ownership"
            onClick={props.onTransferOwnership}
          >
            Make owner
          </Button>
        </Show>
        <Show
          when={showRoleActions()}
          fallback={
            <Chip tone="neutral">
              {isSelf() ? "You" : (props.account.roleName ?? props.account.role)}
            </Chip>
          }
        >
          <select
            class="h-11 w-full rounded-lg border border-input bg-surface px-2.5 text-base text-foreground outline-none transition-colors focus-visible:border-ring focus-visible:ring-2 focus-visible:ring-ring/50 disabled:opacity-50 sm:h-8 sm:w-auto sm:text-xs"
            value={props.roleValue}
            onChange={(event) => props.onRoleChange(event.currentTarget.value)}
            disabled={props.changeRolePending || ownerLocked()}
            aria-label={`Role for ${props.account.name} (${props.account.email})`}
            title={ownerLocked() ? "Only a tenant owner can change the owner role" : undefined}
          >
            <For each={props.roleChoices}>
              {(option) => (
                <option
                  value={option.value}
                  disabled={!option.assignable}
                  selected={option.value === props.roleValue}
                >
                  {option.assignable
                    ? option.label
                    : `${option.label} — ${option.blockedReason ?? "Not available"}`}
                </option>
              )}
            </For>
          </select>
          <Button
            size="sm"
            class="min-h-11 sm:min-h-0"
            variant="destructive"
            aria-label={`Remove ${props.account.name} (${props.account.email})`}
            onClick={props.onRemove}
            disabled={props.removePending || ownerLocked()}
            title={ownerLocked() ? "Only a tenant owner can remove an owner" : undefined}
          >
            Remove
          </Button>
        </Show>
      </div>
    </li>
  );
}
