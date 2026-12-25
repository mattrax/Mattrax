import { Badge, EmptyState, LoadingState } from "@mattrax/ui";
import { For, Show } from "solid-js";
import { BillingBadge, ErrorAlert, ServicesHead } from "~/components/services";
import { ServicesShell } from "~/components/services/shell";
import { createLoader } from "~/lib/loader";
import { hostOf } from "~/lib/server-origin";
import { session } from "~/services/auth-client";
import { errorMessage, listServers } from "~/services/client";
import type { Server, Tenant } from "~/services/client";
import { tenantPagePath } from "~/services/paths";

function TenantRow(props: { server: Server; tenant: Tenant }) {
  return (
    <li>
      <a
        href={tenantPagePath(props.server.server_key, props.tenant.tenant_id)}
        class="flex flex-wrap items-center gap-x-4 gap-y-2 px-5 py-4 hover:bg-hover"
      >
        <p class="min-w-0 flex-1 truncate text-sm font-medium text-foreground">{props.tenant.name}</p>
        <div class="flex flex-wrap items-center gap-2">
          <Show when={props.server.hosted}>
            <BillingBadge status={props.tenant.subscription ?? "none"} />
          </Show>
          <span class="text-xs text-muted-foreground">
            {props.tenant.permissions.length} {props.tenant.permissions.length === 1 ? "permission" : "permissions"}
          </span>
        </div>
      </a>
    </li>
  );
}

function ServerCard(props: { server: Server }) {
  return (
    <section class="overflow-hidden rounded-xl border border-border bg-card shadow-card">
      <div class="flex flex-wrap items-center gap-x-4 gap-y-2 border-b border-border bg-surface px-5 py-3">
        <div class="min-w-0 flex-1">
          <p class="truncate text-sm font-semibold text-foreground">{props.server.hosted ? "Mattrax Cloud" : hostOf(props.server.origin)}</p>
          <p class="mt-0.5 truncate font-mono text-xs text-muted-foreground">{props.server.server_key}</p>
        </div>
        <Badge variant={props.server.connected ? "success" : "subtle"} dot={props.server.connected ? "success" : "neutral"}>
          {props.server.connected ? "Connected" : "Offline"}
        </Badge>
      </div>
      <Show
        when={props.server.tenants.length > 0}
        fallback={<p class="px-5 py-4 text-sm text-muted-foreground">This server isn't connected, so it can't tell us which of its tenants you can use.</p>}
      >
        <ul class="divide-y divide-border">
          <For each={props.server.tenants}>{(tenant) => <TenantRow server={props.server} tenant={tenant} />}</For>
        </ul>
      </Show>
    </section>
  );
}

export default function ServicesIndexPage() {
  const servers = createLoader(
    () => (session().status === "signedIn" ? session() : null),
    (state) => (state ? listServers() : Promise.resolve<Server[]>([])),
  );

  return (
    <>
      <ServicesHead title="Tenants" />
      <ServicesShell page="Tenants" title="Tenants" description="Tenants on the servers you signed in to with your Mattrax account, as each server reports your access right now.">
        <ErrorAlert title="Could not load your tenants" message={servers.error() ? errorMessage(servers.error()) : null} />
        <Show when={servers.data()} fallback={<Show when={!servers.error()}><LoadingState label="Loading tenants" /></Show>}>
          {(list) => (
            <Show
              when={list().length > 0}
              fallback={
                <EmptyState
                  title="No tenants yet"
                  description="Sign in to a Mattrax server with your Mattrax account. Its tenants that give you a permission appear here while the server is connected."
                />
              }
            >
              <div class="space-y-4">
                <For each={list()}>{(server) => <ServerCard server={server} />}</For>
              </div>
            </Show>
          )}
        </Show>
      </ServicesShell>
    </>
  );
}
