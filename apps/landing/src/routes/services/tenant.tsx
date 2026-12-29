import { Badge, Button, CreditCard, Skeleton } from "@mattrax/ui";
import { useParams } from "@solidjs/router";
import { For, Show } from "solid-js";
import {
  DetailList,
  DetailRow,
  ErrorAlert,
  Section,
  ServerIcon,
  serverLabel,
  ServicesHead,
  StatusDot,
  TenantTile,
} from "~/components/services";
import { ServicesShell, signedIn } from "~/components/services/shell";
import { createAction } from "~/lib/actions";
import { createLoader } from "~/lib/loader";
import { errorMessage, getTenant, servicesFetch } from "~/services/core/client";
import { tenantBillingPath } from "~/services/core/paths";
import type { ConnectedServer, Tenant } from "~/services/core/client";

async function openTenantBilling(server: string, tenant: string) {
  const session = await servicesFetch<{ kind: "checkout" | "portal"; url: string }>(tenantBillingPath(server, tenant), { method: "POST" });
  window.location.assign(session.url);
}

const DetailRowSkeleton = () => (
  <div class="grid min-h-12 gap-1 py-2.5 first:pt-0 last:pb-0 sm:grid-cols-[10rem_1fr] sm:items-center sm:gap-4">
    <Skeleton class="h-4 w-24" />
    <Skeleton class="h-4 w-64" />
  </div>
);

function TenantSkeleton() {
  return (
    <div class="space-y-6" aria-busy="true">
      <span class="sr-only">Loading tenant</span>
      <Section title="Server">
        <div class="divide-y divide-border">
          <DetailRowSkeleton />
          <DetailRowSkeleton />
          <DetailRowSkeleton />
          <DetailRowSkeleton />
        </div>
      </Section>
      <Section
        title="Your access"
        description="What this tenant's access gives your Mattrax account, as its server reports it now."
      >
        <div class="flex flex-wrap gap-2">
          <Skeleton class="h-5 w-28 rounded-full" />
          <Skeleton class="h-5 w-28 rounded-full" />
          <Skeleton class="h-5 w-28 rounded-full" />
          <Skeleton class="h-5 w-28 rounded-full" />
        </div>
      </Section>
    </div>
  );
}

function Billing(props: { server: ConnectedServer; tenant: Tenant }) {
  const { busy, error, run } = createAction();

  return (
    <Section
      title={
        <>
          <CreditCard class="size-4 text-muted-foreground" />
          Billing
        </>
      }
      description="A few active devices are free. Subscribe to enroll more; active devices above the free ones are metered each month."
      footerNote="This tenant is its own Stripe customer, so its billing stays with it whoever manages it. Your server confirms you may manage billing first."
      footer={
        <Button
          type="button"
          size="sm"
          pending={busy() === "billing"}
          disabled={busy() !== null}
          onClick={() => void run("billing", () => openTenantBilling(props.server.server_key, props.tenant.tenant_id))}
        >
          Billing
        </Button>
      }
    >
      <ErrorAlert title="Billing failed" message={error()} />
    </Section>
  );
}

export default function TenantPage() {
  const params = useParams<{ server: string; tenant: string }>();
  const tenant = createLoader(
    () => {
      const user = signedIn()?.user.id;
      return user ? { server: params.server, tenant: params.tenant, user } : null;
    },
    (key): Promise<Awaited<ReturnType<typeof getTenant>> | null> =>
      key ? getTenant(key.server, key.tenant) : Promise.resolve(null),
  );

  return (
    <>
      <ServicesHead title={tenant.data()?.tenant.name ?? "Tenant"} />
      <ServicesShell
        page={tenant.data()?.tenant.name ?? "Tenant"}
        parent={{ label: "Tenants", href: "/services" }}
        leading={
          <Show when={tenant.data()} fallback={<Skeleton class="size-11 rounded-lg" />}>
            {(current) => <TenantTile size="lg" name={current().tenant.name} />}
          </Show>
        }
        title={
          <Show when={tenant.data()} fallback={<Skeleton class="h-7 w-56" />}>
            {(current) => current().tenant.name}
          </Show>
        }
        description={
          <Show when={tenant.data()} fallback={<Skeleton class="mt-1.5 h-4 w-32" />}>
            {(current) => `on ${serverLabel(current().server)}`}
          </Show>
        }
      >
        <ErrorAlert title="Could not load the tenant" message={tenant.error() ? errorMessage(tenant.error()) : null} />
        <Show when={!tenant.error()}>
          <Show when={tenant.data()} fallback={<TenantSkeleton />}>
            {(current) => (
              <>
                <Section
                  title="Server"
                  description={current().server.hosted ? "Hosted by Mattrax Cloud." : "A self-hosted Mattrax server."}
                >
                  <DetailList>
                    <DetailRow label="Server">
                      <span class="flex items-center gap-2">
                        <ServerIcon hosted={current().server.hosted} size="sm" />
                        <span>{serverLabel(current().server)}</span>
                        <StatusDot connected />
                      </span>
                    </DetailRow>
                    <DetailRow label="Address">{current().server.origin}</DetailRow>
                    <DetailRow label="Tenant ID" mono copy={current().tenant.tenant_id}>
                      {current().tenant.tenant_id}
                    </DetailRow>
                    <DetailRow label="Server key" mono copy={current().server.server_key}>
                      {current().server.server_key}
                    </DetailRow>
                  </DetailList>
                </Section>
                <Section
                  title="Your access"
                  description="What this tenant's access gives your Mattrax account, as its server reports it now."
                >
                  <div class="flex flex-wrap gap-2">
                    <For each={current().tenant.permissions}>
                      {(permission) => (
                        <Badge variant="outline" class="font-mono text-[11px]">
                          {permission}
                        </Badge>
                      )}
                    </For>
                  </div>
                </Section>
                <Show when={current().server.hosted && current().tenant.permissions.includes("billing:manage")}>
                  <Billing server={current().server} tenant={current().tenant} />
                </Show>
              </>
            )}
          </Show>
        </Show>
      </ServicesShell>
    </>
  );
}
