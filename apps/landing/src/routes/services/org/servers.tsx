import { Badge, EmptyState, LoadingState, Server } from "@mattrax/ui";
import { useParams } from "@solidjs/router";
import { For, Show } from "solid-js";
import { CommandBlock, ErrorAlert, LinkStatusBadge, ServicesHead } from "~/components/services";
import { ServicesShell } from "~/components/services/shell";
import { createLoader } from "~/lib/loader";
import { createMemberships, membershipFor } from "~/lib/memberships";
import { hostOf } from "~/lib/server-origin";
import { errorMessage, formatAgo, formatDate, listLinks } from "~/services/client";
import type { Link } from "~/services/client";
import { serverPagePath } from "~/services/paths";

const row = "group flex items-center gap-4 px-5 py-4 outline-none transition-colors hover:bg-hover focus-visible:bg-hover";

/** Every linked server in the organisation, with its heartbeat-reported state. */
export default function ServersPage() {
  const params = useParams<{ org: string }>();
  const memberships = createMemberships();
  const links = createLoader(
    () => params.org,
    (org) => listLinks(org),
  );
  const name = () => membershipFor(memberships.data(), params.org)?.organization.name;

  return (
    <>
      <ServicesHead title="Servers" />
      <ServicesShell page="Servers" org={params.org} title="Servers" description={name() ? `Mattrax servers linked to ${name()}.` : undefined}>
        <ErrorAlert title="Could not load the servers" message={links.error() ? errorMessage(links.error()) : null} />
        <Show when={links.data()} fallback={<Show when={!links.error()}><LoadingState label="Loading servers" /></Show>}>
          {(list) => (
            <Show
              when={list().links.length > 0}
              fallback={
                <EmptyState
                  icon={<Server />}
                  title="Link a tenant from your Mattrax server"
                  description={
                    <div class="space-y-3">
                      <p>Run this on the server, then approve the request it opens. Read the linking guide in the docs first.</p>
                      <CommandBlock command="mttx services link" />
                    </div>
                  }
                />
              }
            >
              <ul class="divide-y divide-border overflow-hidden rounded-xl border border-border bg-card shadow-card">
                <For each={list().links}>{(link) => <ServerRow org={params.org} link={link} />}</For>
              </ul>
              <p class="text-xs text-subtle-foreground">
                Billable devices this period: {list().billable_devices}. Each hosted tenant includes 5 devices free.
              </p>
            </Show>
          )}
        </Show>
      </ServicesShell>
    </>
  );
}

function ServerRow(props: { org: string; link: Link }) {
  const host = () => hostOf(props.link.server_origin);
  return (
    <li>
      <a class={row} href={serverPagePath(props.org, props.link.id)}>
        <span class="flex size-9 shrink-0 items-center justify-center rounded-lg border border-border bg-surface text-muted-foreground">
          <Server class="size-4" />
        </span>
        <span class="min-w-0 flex-1">
          <span class="block truncate text-sm font-medium text-foreground">{props.link.tenant_name}</span>
          <span class="block truncate text-xs text-muted-foreground">
            {host()}
            <Show when={!props.link.hosted}>{" · reported by the server"}</Show>
            <Show when={props.link.server_version}>{(version) => ` · ${version()}`}</Show>
          </span>
          <Show when={props.link.warnings.length > 0}>
            <span class="mt-1 block text-xs text-warning">
              {props.link.warnings.length} {props.link.warnings.length === 1 ? "warning" : "warnings"}
            </span>
          </Show>
        </span>
        <span class="hidden shrink-0 flex-col items-end gap-1.5 text-xs text-muted-foreground sm:flex">
          <span class="flex items-center gap-2">
            <Badge variant="outline">{props.link.hosted ? "Hosted" : "Self-hosted"}</Badge>
            <LinkStatusBadge status={props.link.status} />
          </span>
          <span>
            {props.link.active_devices} devices ·{" "}
            {props.link.last_heartbeat_at ? `heartbeat ${formatAgo(props.link.last_heartbeat_at)}` : "no heartbeat yet"}
          </span>
          <Show when={props.link.apns_expires_at}>{(expires) => <span>APNs certificate until {formatDate(expires())}</span>}</Show>
        </span>
      </a>
    </li>
  );
}
