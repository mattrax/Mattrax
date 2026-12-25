import { Badge, Button, LoadingState } from "@mattrax/ui";
import { useParams } from "@solidjs/router";
import { For, Show } from "solid-js";
import { BillingBadge, DetailList, DetailRow, ErrorAlert, Section, ServicesHead } from "~/components/services";
import { ServicesShell } from "~/components/services/shell";
import { createAction } from "~/lib/actions";
import { isLiveSubscription, openTenantBilling } from "~/lib/billing";
import { createLoader } from "~/lib/loader";
import { errorMessage, formatAgo, getTenant } from "~/services/client";
import type { TenantDetail } from "~/services/client";

function Billing(props: { tenant: TenantDetail }) {
  const { busy, error, run } = createAction();
  const live = () => isLiveSubscription(props.tenant.subscription_status);

  return (
    <Section
      title="Billing"
      badge={<BillingBadge status={props.tenant.subscription_status ?? "none"} />}
      description={
        live()
          ? "Active devices above the first 5 are metered each month."
          : "Without a subscription this tenant can enroll up to 5 active devices. Subscribe to enroll more."
      }
      footerNote="This tenant is its own Stripe customer, so its billing stays with it whoever manages it. Your server confirms you may manage billing first."
      footer={
        <Button
          type="button"
          size="sm"
          variant={live() ? "outline" : "default"}
          pending={busy() === "billing"}
          disabled={busy() !== null}
          onClick={() => void run("billing", () => openTenantBilling(props.tenant.server_key, props.tenant.tenant_id))}
        >
          {live() ? "Manage billing" : "Subscribe"}
        </Button>
      }
    >
      <ErrorAlert title="Billing failed" message={error()} />
      <DetailList>
        <DetailRow label="Enrollment limit">{props.tenant.enrollment_limit === null ? "None" : `${props.tenant.enrollment_limit} active devices`}</DetailRow>
      </DetailList>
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
      <ServicesHead title={tenant.data()?.name ?? "Tenant"} />
      <ServicesShell page={tenant.data()?.name ?? "Tenant"} parent={{ label: "Tenants", href: "/services" }} title={tenant.data()?.name ?? "Tenant"}>
        <ErrorAlert title="Could not load the tenant" message={tenant.error() ? errorMessage(tenant.error()) : null} />
        <Show when={tenant.data()} fallback={<Show when={!tenant.error()}><LoadingState label="Loading tenant" /></Show>}>
          {(current) => (
            <>
              <Section
                title="Server"
                badge={
                  <Badge variant={current().connected ? "success" : "subtle"} dot={current().connected ? "success" : "neutral"}>
                    {current().connected ? "Connected" : "Offline"}
                  </Badge>
                }
                description={current().hosted ? "Hosted by Mattrax Cloud." : "A self-hosted Mattrax server."}
              >
                <DetailList>
                  <Show when={current().origin}>
                    {(origin) => (
                      <DetailRow label="Address">
                        {origin()}
                        <Show when={!current().hosted && !current().origin_confirmed}>
                          {" "}
                          <Badge variant="subtle">Unconfirmed</Badge>
                        </Show>
                      </DetailRow>
                    )}
                  </Show>
                  <DetailRow label="Tenant ID" mono copy={current().tenant_id}>
                    {current().tenant_id}
                  </DetailRow>
                  <DetailRow label="Server key" mono copy={current().server_key}>
                    {current().server_key}
                  </DetailRow>
                  <Show when={current().version}>{(version) => <DetailRow label="Version">{version()}</DetailRow>}</Show>
                  <DetailRow label="Last seen">{formatAgo(current().last_seen_at)}</DetailRow>
                  <Show when={current().deleted}>
                    <DetailRow label="Status">Deleted on the server</DetailRow>
                  </Show>
                </DetailList>
              </Section>
              <Section title="Your access" description="What this tenant's access gives your Mattrax account, as its server last published it.">
                <div class="flex flex-wrap gap-2">
                  <For each={current().permissions}>{(permission) => <Badge variant="outline">{permission}</Badge>}</For>
                </div>
              </Section>
              <Show when={current().hosted && current().permissions.includes("billing:manage")}>
                <Billing tenant={current()} />
              </Show>
            </>
          )}
        </Show>
      </ServicesShell>
    </>
  );
}
