import { Badge, EmptyState, LoadingState } from "@mattrax/ui";
import { For, Show } from "solid-js";
import { BillingBadge, ErrorAlert, ServicesHead } from "~/components/services";
import { ServicesShell } from "~/components/services/shell";
import { createLoader } from "~/lib/loader";
import { hostOf } from "~/lib/server-origin";
import { session } from "~/services/auth-client";
import { errorMessage, listTenants } from "~/services/client";
import type { Tenant } from "~/services/client";
import { CLAIM_PAGE_PATH, tenantPagePath } from "~/services/paths";

function TenantRow(props: { tenant: Tenant }) {
  return (
    <li>
      <a
        href={tenantPagePath(props.tenant.server_key, props.tenant.tenant_id)}
        class="flex flex-wrap items-center gap-x-4 gap-y-2 px-5 py-4 hover:bg-hover"
      >
        <div class="min-w-0 flex-1">
          <p class="flex items-center gap-2 truncate text-sm font-medium text-foreground">
            {props.tenant.name}
            <Show when={props.tenant.deleted}>
              <Badge variant="subtle">Deleted</Badge>
            </Show>
          </p>
          <p class="mt-0.5 truncate text-xs text-muted-foreground">
            {props.tenant.hosted ? "Mattrax Cloud" : props.tenant.origin ? hostOf(props.tenant.origin) : "Self-hosted server"}
          </p>
        </div>
        <div class="flex flex-wrap items-center gap-2">
          <Badge variant={props.tenant.connected ? "success" : "subtle"} dot={props.tenant.connected ? "success" : "neutral"}>
            {props.tenant.connected ? "Connected" : "Offline"}
          </Badge>
          <Show when={!props.tenant.hosted && !props.tenant.origin_confirmed}>
            <Badge variant="subtle">Unconfirmed address</Badge>
          </Show>
          <Show when={props.tenant.hosted}>
            <BillingBadge status={props.tenant.subscription_status ?? "none"} />
          </Show>
          <span class="text-xs text-muted-foreground">
            {props.tenant.permissions.length} {props.tenant.permissions.length === 1 ? "permission" : "permissions"}
          </span>
        </div>
      </a>
    </li>
  );
}

export default function ServicesIndexPage() {
  const tenants = createLoader(
    () => (session().status === "signedIn" ? session() : null),
    (state) => (state ? listTenants() : Promise.resolve<Tenant[]>([])),
  );

  return (
    <>
      <ServicesHead title="Tenants" />
      <ServicesShell page="Tenants" title="Tenants" description="Tenants whose access gives your Mattrax account a permission, as their servers last published it.">
        <ErrorAlert title="Could not load your tenants" message={tenants.error() ? errorMessage(tenants.error()) : null} />
        <Show when={tenants.data()} fallback={<Show when={!tenants.error()}><LoadingState label="Loading tenants" /></Show>}>
          {(list) => (
            <Show
              when={list().length > 0}
              fallback={
                <EmptyState
                  title="No tenants yet"
                  description={
                    <>
                      A tenant appears here once its server publishes access for your Mattrax account. Running your own server?{" "}
                      <a class="underline" href={CLAIM_PAGE_PATH}>
                        Claim it
                      </a>{" "}
                      to create tenants on it.
                    </>
                  }
                />
              }
            >
              <ul class="divide-y divide-border overflow-hidden rounded-xl border border-border bg-card shadow-card">
                <For each={list()}>{(tenant) => <TenantRow tenant={tenant} />}</For>
              </ul>
            </Show>
          )}
        </Show>
      </ServicesShell>
    </>
  );
}
