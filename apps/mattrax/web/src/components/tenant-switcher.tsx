import { useNavigate } from "@solidjs/router";
import { For, Show } from "solid-js";
import {
  cn,
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
  IdentityRow,
} from "@mattrax/ui";
import { Building2, ChevronsUpDown, Plus } from "~/components/icons";
import type { TenantSummary } from "~/lib/api";
import { rememberTenant } from "~/lib/tenants";

export function tenantInitials(name: string) {
  return name
    .split(/\s+/)
    .slice(0, 2)
    .map((part) => part[0]?.toUpperCase() ?? "")
    .join("");
}

export default function TenantSwitcher(props: {
  active: TenantSummary | undefined;
  tenants: TenantSummary[];
  canCreate: boolean;
  collapsed?: boolean;
  onNavigate?: () => void;
}) {
  const navigate = useNavigate();

  const mark = (tenant: TenantSummary | undefined) => (
    <span
      aria-hidden="true"
      class={cn(
        "flex shrink-0 items-center justify-center rounded-sm bg-card font-semibold leading-none text-foreground/70 ring-1 ring-inset ring-border transition-colors group-hover:text-foreground",
        props.collapsed ? "size-6 text-xs" : "size-5 text-xs",
      )}
    >
      <Show when={tenant} fallback={<Building2 class="size-3.5" />}>
        {(current) => tenantInitials(current().name)}
      </Show>
    </span>
  );

  return (
    <DropdownMenu placement="bottom-start">
      <DropdownMenuTrigger
        class={cn(
          "group flex min-w-0 items-center text-left transition-colors",
          props.collapsed
            ? "mx-auto h-9 w-10 justify-center rounded-md hover:bg-hover"
            : "h-8 w-full rounded-md px-2 hover:bg-hover",
        )}
        title={props.active ? `Switch tenant: ${props.active.name}` : "Select tenant"}
      >
        <span class="sr-only">Switch tenant: </span>
        <Show
          when={!props.collapsed}
          fallback={
            <>
              {mark(props.active)}
              <span class="sr-only">{props.active?.name ?? "Select tenant"}</span>
            </>
          }
        >
          <IdentityRow
            class="w-full"
            media={mark(props.active)}
            labelClass="text-muted-foreground transition-colors group-hover:text-foreground group-data-[expanded]:text-foreground"
            label={props.active?.name ?? "Select tenant"}
            trailing={<ChevronsUpDown class="size-3.5 shrink-0" />}
          />
        </Show>
      </DropdownMenuTrigger>

      <DropdownMenuContent class="max-h-128 w-68">
        <DropdownMenuGroup>
          <Show
            when={props.tenants.length > 0}
            fallback={
              <div class="px-2.5 py-3 text-xs text-muted-foreground">
                You don't have access to any tenants yet.
              </div>
            }
          >
            <DropdownMenuRadioGroup
              value={props.active?.id}
              onValueChange={(id) => {
                rememberTenant(id);
                props.onNavigate?.();
                navigate(`/t/${id}`);
              }}
            >
              <For each={props.tenants}>
                {(tenant) => (
                  <DropdownMenuRadioItem
                    value={tenant.id}
                    indicator="check"
                    class="h-10 cursor-pointer"
                  >
                    <IdentityRow
                      class="w-full"
                      media={mark(tenant)}
                      label={tenant.name}
                      subtitle={
                        tenant.permissions.includes("administrator") ? "Administrator" : "Member"
                      }
                    />
                  </DropdownMenuRadioItem>
                )}
              </For>
            </DropdownMenuRadioGroup>
          </Show>
        </DropdownMenuGroup>
        <Show when={props.canCreate}>
          <DropdownMenuSeparator />
          <DropdownMenuItem as="a" href="/new" class="h-9">
            <span class="flex size-6 items-center justify-center rounded-xs border border-dashed border-border text-muted-foreground">
              <Plus class="size-3.5" />
            </span>
            Create tenant
          </DropdownMenuItem>
        </Show>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
