import { Badge, Button, LoadingState } from "@mattrax/ui";
import { useParams } from "@solidjs/router";
import { For, Show } from "solid-js";
import { DetailList, DetailRow, ErrorAlert, Section, ServicesHead } from "~/components/services";
import { ServicesShell } from "~/components/services/shell";
import { createAction } from "~/lib/actions";
import { openTenantBilling } from "~/lib/billing";
import { createLoader } from "~/lib/loader";
import { errorMessage, getTenant } from "~/services/client";
import type { Server, Tenant } from "~/services/client";

function Billing(props: { server: Server; tenant: Tenant }) {
  const { busy, error, run } = createAction();

  return (
    <Section
      title="Billing"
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
    () => ({ server: params.server, tenant: params.tenant }),
    (key) => getTenant(key.server, key.tenant),
  );

  return (
    <>
      <ServicesHead title={tenant.data()?.tenant.name ?? "Tenant"} />
      <ServicesShell page={tenant.data()?.tenant.name ?? "Tenant"} parent={{ label: "Tenants", href: "/services" }} title={tenant.data()?.tenant.name ?? "Tenant"}>
        <ErrorAlert title="Could not load the tenant" message={tenant.error() ? errorMessage(tenant.error()) : null} />
        <Show when={tenant.data()} fallback={<Show when={!tenant.error()}><LoadingState label="Loading tenant" /></Show>}>
          {(current) => (
            <>
              <Section
                title="Server"
                badge={
                  <Badge variant={current().server.connected ? "success" : "subtle"} dot={current().server.connected ? "success" : "neutral"}>
                    {current().server.connected ? "Connected" : "Offline"}
                  </Badge>
                }
                description={current().server.hosted ? "Hosted by Mattrax Cloud." : "A self-hosted Mattrax server."}
              >
                <DetailList>
                  <DetailRow label="Address">{current().server.origin}</DetailRow>
                  <DetailRow label="Tenant ID" mono copy={current().tenant.tenant_id}>
                    {current().tenant.tenant_id}
                  </DetailRow>
                  <DetailRow label="Server key" mono copy={current().server.server_key}>
                    {current().server.server_key}
                  </DetailRow>
                </DetailList>
              </Section>
              <Section title="Your access" description="What this tenant's access gives your Mattrax account, as its server reports it now.">
                <div class="flex flex-wrap gap-2">
                  <For each={current().tenant.permissions}>{(permission) => <Badge variant="outline">{permission}</Badge>}</For>
                </div>
              </Section>
              <Show when={current().server.hosted && current().tenant.permissions.includes("billing:manage")}>
                <Billing server={current().server} tenant={current().tenant} />
              </Show>
            </>
          )}
        </Show>
      </ServicesShell>
    </>
  );
}
