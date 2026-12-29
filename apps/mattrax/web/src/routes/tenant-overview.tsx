import {
  Alert,
  Badge,
  Button,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@mattrax/ui";
import type { BadgeProps } from "@mattrax/ui";
import { createEffect, createSignal, For, Show } from "solid-js";
import { useNavigate, useParams } from "@solidjs/router";
import DashboardShell from "~/components/dashboard-shell";
import { EmptyState, ErrorText, Page, PageHeader, Panel } from "~/components/layout";
import CopyValue from "~/components/ui/copy-value";
import { getDomains, getSession, getTenant, isStatus } from "~/lib/api/api";
import type {
  DnsRecordStatus,
  DomainsView,
  DomainStatus,
  ServicesState,
  SessionInfo,
  TenantServices,
  TenantView,
} from "~/lib/api/api";
import { servicesTenantUrl } from "~/lib/creation/creation";
import { shell } from "~/lib/ui/shell";

function has(detail: TenantView, permission: string) {
  return detail.permissions.includes(permission);
}

const SERVICES_STATE: Record<ServicesState, string> = {
  connected: "Connected",
  disconnected: "Disconnected",
  off: "Off",
};

function ServicesPanel(props: { tenantId: string; services: TenantServices }) {
  const health = () => shell()?.services;
  const manageUrl = () => {
    const url = shell()?.servicesUrl;
    const keyId = health()?.key_id;
    return url && keyId ? servicesTenantUrl(url, keyId, props.tenantId) : null;
  };
  const free = () => {
    const allowed = props.services.allowance?.allowed_devices;
    return allowed === null || allowed === undefined ? undefined : { allowed };
  };
  return (
    <Panel
      title="Mattrax Cloud Services"
      description="This server's connection to Mattrax Cloud Services, which signs Apple push certificates and holds billing."
      actions={
        <Show when={manageUrl()}>
          {(url) => (
            <Button as="a" size="sm" variant="outline" href={url()} target="_blank" rel="noopener">
              Manage on Mattrax
            </Button>
          )}
        </Show>
      }
    >
      <div class="space-y-3">
        <Show when={free()}>
          {(free) => (
            <Alert tone={props.services.active_devices >= free().allowed ? "warning" : "info"}>
              {Math.min(props.services.active_devices, free().allowed)} of {free().allowed} free devices on Mattrax Cloud.{" "}
              <Show when={manageUrl()} fallback="Subscribe on Mattrax to enroll more.">
                {(url) => (
                  <a class="underline" href={url()} target="_blank" rel="noopener">
                    Subscribe on Mattrax
                  </a>
                )}
              </Show>
            </Alert>
          )}
        </Show>
        <dl class="grid gap-3 text-sm sm:grid-cols-2">
          <div>
            <dt class="text-xs text-muted-foreground">Status</dt>
            <dd>{SERVICES_STATE[health()?.state ?? "off"]}</dd>
          </div>
          <Show when={health()?.key_id}>
            {(keyId) => (
              <div>
                <dt class="text-xs text-muted-foreground">Server key</dt>
                <dd>
                  <CopyValue value={keyId()} label="server key ID" />
                </dd>
              </div>
            )}
          </Show>
          <Show when={health()?.state !== "off"}>
            <div>
              <dt class="text-xs text-muted-foreground">Active devices</dt>
              <dd>{props.services.active_devices}</dd>
            </div>
          </Show>
        </dl>
      </div>
    </Panel>
  );
}

const DNS_STATUS: Record<
  DnsRecordStatus["status"],
  { label: string; variant: BadgeProps["variant"]; dot: BadgeProps["dot"] }
> = {
  ok: { label: "Found", variant: "success", dot: "success" },
  missing: { label: "Missing", variant: "destructive", dot: "destructive" },
  mismatch: { label: "Different value", variant: "warning", dot: "warning" },
  unknown: { label: "Couldn't check", variant: "subtle", dot: "neutral" },
};

const DNS_PURPOSE: Record<DnsRecordStatus["purpose"], string> = {
  verification: "Proves ownership",
  "windows-discovery": "Windows enrollment",
  "android-discovery": "Android enrollment",
  management: "Device management",
};

function DomainRecords(props: { domain: DomainStatus }) {
  return (
    <div class="space-y-3">
      <div class="flex flex-wrap items-center gap-2 text-sm">
        <span class="font-mono text-xs">{props.domain.domain}</span>
        <Badge variant={props.domain.verified ? "success" : "outline"}>
          {props.domain.verified ? "Verified" : "Not verified"}
        </Badge>
        <Show when={props.domain.trusted}>
          <Badge variant="info">Trusted by this server</Badge>
        </Show>
      </div>
      <Table>
        <TableHeader>
          <TableRow>
            <TableHead>Type</TableHead>
            <TableHead>Name</TableHead>
            <TableHead>Value</TableHead>
            <TableHead>Status</TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          <For each={props.domain.records}>
            {(record) => (
              <TableRow>
                <TableCell>
                  <span class="font-mono text-xs">{record.record_type}</span>
                  <p class="text-xs text-muted-foreground">{DNS_PURPOSE[record.purpose]}</p>
                </TableCell>
                <TableCell class="font-mono text-xs">{record.name}</TableCell>
                <TableCell class="whitespace-normal">
                  <CopyValue value={record.value} label="DNS value" />
                  <Show when={record.status === "mismatch" && record.found.length > 0}>
                    <p class="mt-1 text-xs text-muted-foreground">
                      Found <span class="font-mono">{record.found.join(", ")}</span>
                    </p>
                  </Show>
                </TableCell>
                <TableCell>
                  <Badge variant={DNS_STATUS[record.status].variant} dot={DNS_STATUS[record.status].dot}>
                    {DNS_STATUS[record.status].label}
                  </Badge>
                </TableCell>
              </TableRow>
            )}
          </For>
        </TableBody>
      </Table>
      <Show when={props.domain.domain_connect}>
        {(connect) => (
          <div class="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-border p-3">
            <p class="text-sm text-muted-foreground">Add these records in one step with your DNS provider.</p>
            <Button as="a" href={connect().apply_url} target="_blank" rel="noopener">
              Set up with {connect().provider_name}
            </Button>
          </div>
        )}
      </Show>
    </div>
  );
}

function DomainsPanel(props: { tenantId: string }) {
  const [view, setView] = createSignal<DomainsView | undefined>(undefined);
  const [error, setError] = createSignal<unknown>(null);
  const [checking, setChecking] = createSignal(false);

  const load = (id: string) => {
    setError(null);
    setChecking(true);
    getDomains({ path: { tenant: id } })
      .then(setView, setError)
      .finally(() => setChecking(false));
  };

  createEffect(
    () => props.tenantId,
    (id) => {
      if (id) load(id);
    },
  );

  return (
    <Panel
      title="Domains"
      description="Addresses devices use to reach Mattrax, and the DNS records that point your domain at it."
      actions={
        <Button size="sm" variant="outline" disabled={checking()} onClick={() => load(props.tenantId)}>
          Check again
        </Button>
      }
    >
      <div class="space-y-4">
        <ErrorText error={error()} />
        <Show
          when={view()}
          fallback={
            <Show when={!error()}>
              <p class="text-sm text-muted-foreground">Loading…</p>
            </Show>
          }
        >
          {(current) => (
            <>
              <div class="space-y-1.5">
                <p class="text-xs text-muted-foreground">Management URL</p>
                <CopyValue value={current().management_url} label="management URL" />
                <p class="text-xs leading-5 text-muted-foreground">
                  Devices use this address to reach Mattrax. Apple devices keep it for as long as they're enrolled.
                </p>
              </div>
              <Show
                when={current().domain}
                fallback={
                  <EmptyState
                    title="No domain set"
                    description="Set tenant.domain in mattrax.yaml to enable Windows and Android discovery from your organisation's own domain."
                  />
                }
              >
                {(domain) => <DomainRecords domain={domain()} />}
              </Show>
            </>
          )}
        </Show>
      </div>
    </Panel>
  );
}

export default function TenantOverviewPage() {
  const params = useParams<{ tenant: string }>();
  const navigate = useNavigate();
  const [detail, setDetail] = createSignal<TenantView | undefined>(undefined);
  const [session, setSession] = createSignal<SessionInfo | undefined>(undefined);
  const [error, setError] = createSignal<unknown>(null);

  const load = (id: string) => {
    setError(null);
    setDetail(undefined);
    getTenant({ path: { tenant: id } }).then(setDetail, (error_: unknown) => {
      if (isStatus(error_, 401)) navigate(`/login/${encodeURIComponent(id)}`, { replace: true });
      else setError(error_);
    });
    getSession().then(setSession, setError);
  };

  createEffect(
    () => params.tenant,
    (id) => {
      if (id) load(id);
    },
  );

  return (
    <DashboardShell tenantId={params.tenant} page="Overview">
      <Page>
        <Show
          when={!isStatus(error(), 403, "no-access")}
          fallback={
            <EmptyState
              title="You don't have access to this tenant"
              description="Your sign-in doesn't grant any permission in it. Ask an administrator for access."
            />
          }
        >
          <ErrorText error={error()} />
          <Show
            when={detail()}
            fallback={
              <Show when={!error()}>
                <p class="text-sm text-muted-foreground">Loading…</p>
              </Show>
            }
          >
            {(current) => (
              <>
                <PageHeader
                  title={current().name}
                  description={
                    <>
                      Tenant ID <CopyValue value={current().id} label="tenant ID" />
                    </>
                  }
                  actions={
                    <Show when={has(current(), "audit:read")}>
                      <Button as="a" size="sm" variant="outline" href={`/t/${current().id}/audit`}>
                        Audit log
                      </Button>
                    </Show>
                  }
                />
                <For each={current().warnings}>
                  {(warning) => <Alert tone="warning">{warning.message}</Alert>}
                </For>

                <Panel title="Your access" description="What your sign-in can do in this tenant.">
                  <dl class="grid gap-3 text-sm sm:grid-cols-2">
                    <div>
                      <dt class="text-xs text-muted-foreground">Signed in with</dt>
                      <dd class="break-all font-mono text-xs">{session()?.actor.provider}</dd>
                    </div>
                    <div>
                      <dt class="text-xs text-muted-foreground">Account</dt>
                      <dd>{session()?.actor.email ?? session()?.actor.subject}</dd>
                    </div>
                    <div class="sm:col-span-2">
                      <dt class="text-xs text-muted-foreground">Permissions</dt>
                      <dd class="mt-1 flex flex-wrap gap-1.5 font-mono text-xs">
                        <For each={current().permissions}>
                          {(permission) => (
                            <span class="rounded bg-surface px-1.5 py-0.5">{permission}</span>
                          )}
                        </For>
                      </dd>
                    </div>
                  </dl>
                </Panel>

                <ServicesPanel tenantId={current().id} services={current().services} />

                <Show when={has(current(), "deployments:read")}>
                  <DomainsPanel tenantId={current().id} />
                </Show>

                <Show when={has(current(), "devices:manage")}>
                  <Panel
                    title="Enrollment URL"
                    description="Share this URL so people can enroll their own devices."
                  >
                    <CopyValue
                      value={`${window.location.origin}/enroll/${current().id}`}
                      label="enrollment URL"
                    />
                  </Panel>
                </Show>
              </>
            )}
          </Show>
        </Show>
      </Page>

    </DashboardShell>
  );
}
