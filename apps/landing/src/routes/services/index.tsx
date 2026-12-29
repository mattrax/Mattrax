import { ChevronRight, Skeleton } from "@mattrax/ui";
import { For, Show } from "solid-js";
import {
  accessSummary,
  ErrorAlert,
  ServerIcon,
  serverLabel,
  ServicesHead,
  StatusDot,
  TenantTile,
} from "~/components/services";
import { ServicesShell, signedIn } from "~/components/services/shell";
import { createLoader } from "~/lib/loader";
import { hostOf, shortKey } from "~/site/server-origin";
import { errorMessage, listServers } from "~/services/edge/client";
import type { ConnectedServer, Server, Tenant } from "~/services/edge/client";
import { tenantPagePath } from "~/services/base/paths";

function TenantRow(props: { server: ConnectedServer; tenant: Tenant }) {
  return (
    <li>
      <a
        href={tenantPagePath(props.server.server_key, props.tenant.tenant_id)}
        class="group flex items-center gap-3 px-4 py-3 transition-colors hover:bg-hover"
      >
        <TenantTile size="sm" name={props.tenant.name} />
        <span class="min-w-0 flex-1">
          <span class="block truncate text-sm font-medium text-foreground">{props.tenant.name}</span>
          <span class="block text-xs text-muted-foreground">{accessSummary(props.tenant.permissions)}</span>
        </span>
        <ChevronRight class="size-3.5 text-subtle-foreground transition-transform group-hover:translate-x-0.5 group-hover:text-foreground" />
      </a>
    </li>
  );
}

function ServerCard(props: { server: Server }) {
  const connected = () => (props.server.status === "connected" ? props.server : null);
  const subtitle = () => {
    const server = props.server;
    if (server.status === "connected") {
      return `${server.hosted ? hostOf(server.origin) : "Self-hosted"} · ${shortKey(server.server_key)}`;
    }
    return `Key ${shortKey(server.server_key)}`;
  };

  return (
    <section class="overflow-hidden rounded-xl border border-border bg-card shadow-card">
      <div class="flex items-center gap-3 border-b border-border bg-surface/60 px-4 py-3">
        <ServerIcon hosted={connected()?.hosted ?? false} size="sm" />
        <div class="min-w-0 flex-1">
          <p class="truncate text-[13px] font-semibold">{serverLabel(props.server)}</p>
          <p class="truncate font-mono text-[11px] text-subtle-foreground">{subtitle()}</p>
        </div>
        <StatusDot connected={props.server.status === "connected"} />
      </div>
      <Show
        when={connected()}
        fallback={
          <p class="px-4 py-3 text-[13px] text-muted-foreground">
            This server is offline, so it can't tell us which of its tenants you can use.
          </p>
        }
      >
        {(server) => (
          <ul class="divide-y divide-border">
            <For each={server().tenants}>{(tenant) => <TenantRow server={server()} tenant={tenant} />}</For>
          </ul>
        )}
      </Show>
    </section>
  );
}

function SkeletonRow() {
  return (
    <div class="flex items-center gap-3 px-4 py-3">
      <Skeleton class="size-8 rounded-md" />
      <div class="min-w-0 flex-1 space-y-1.5">
        <Skeleton class="h-3 w-36" />
        <Skeleton class="h-2.5 w-20" />
      </div>
    </div>
  );
}

function ServerSkeleton() {
  return (
    <section class="overflow-hidden rounded-xl border border-border bg-card shadow-card">
      <div class="flex items-center gap-3 border-b border-border bg-surface/60 px-4 py-3">
        <Skeleton class="size-7 rounded-md" />
        <div class="min-w-0 flex-1 space-y-1.5">
          <Skeleton class="h-3 w-28" />
          <Skeleton class="h-2.5 w-44" />
        </div>
      </div>
      <div class="divide-y divide-border">
        <SkeletonRow />
        <SkeletonRow />
      </div>
    </section>
  );
}

function TenantsSkeleton() {
  return (
    <div class="space-y-4" aria-busy="true">
      <span class="sr-only">Loading tenants</span>
      <ServerSkeleton />
      <ServerSkeleton />
    </div>
  );
}

function NoTenants() {
  return (
    <div class="rounded-xl border border-dashed border-border-strong px-6 py-12 text-center">
      <div class="flex justify-center">
        <ServerIcon hosted={false} size="lg" />
      </div>
      <p class="mt-4 text-sm font-semibold">No tenants yet</p>
      <p class="mx-auto mt-1 max-w-sm text-[13px] text-muted-foreground">
        Sign in to a Mattrax server with your Mattrax account. Its tenants that give you a permission appear here while
        the server is connected.
      </p>
    </div>
  );
}

export default function ServicesIndexPage() {
  const servers = createLoader(
    () => signedIn()?.user.id ?? null,
    (id): Promise<Server[] | null> => (id ? listServers() : Promise.resolve(null)),
  );

  return (
    <>
      <ServicesHead title="Tenants" />
      <ServicesShell
        page="Tenants"
        title="Tenants"
        description="Tenants on the servers you signed in to with your Mattrax account, as each server reports your access right now."
      >
        <ErrorAlert
          title="Could not load your tenants"
          message={servers.error() ? errorMessage(servers.error()) : null}
        />
        <Show
          when={servers.data()}
          fallback={
            <Show when={!servers.error()}>
              <TenantsSkeleton />
            </Show>
          }
        >
          {(list) => (
            <Show when={list().length > 0} fallback={<NoTenants />}>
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
