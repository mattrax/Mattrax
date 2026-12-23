import { Badge, Button, LoadingState } from "@mattrax/ui";
import { useParams } from "@solidjs/router";
import { Show } from "solid-js";
import { BillingBadge, DetailList, DetailRow, ErrorAlert, Section, ServicesHead } from "~/components/services";
import { ServicesShell } from "~/components/services/shell";
import { liveSubscription, listSubscriptions } from "~/lib/billing";
import { createLoader } from "~/lib/loader";
import { createMemberships, membershipFor } from "~/lib/memberships";
import { authClient, authError } from "~/services/auth-client";
import { canManage, errorMessage, formatDate, listLinks } from "~/services/client";
import { billingPagePath } from "~/services/paths";
import { createAction } from "~/lib/actions";

type Subscription = { status: string; trialEnd?: Date | string | null; periodEnd?: Date | string | null; cancelAtPeriodEnd?: boolean | null };

const seconds = (value: Date | string | null | undefined) => (value ? new Date(value).getTime() / 1000 : null);

const labelFor = (billing: string | null) =>
  ({ free: "Free", active: "Paid", none: "Not set up", lapsed: "Lapsed" })[billing ?? "none"] ?? "Not set up";

/** Subscription status, free period and billable devices for the organisation. */
export default function BillingPage() {
  const params = useParams<{ org: string }>();
  const memberships = createMemberships();
  const data = createLoader(
    () => params.org,
    async (org) => {
      const [subscriptions, list] = await Promise.all([listSubscriptions(org), listLinks(org)]);
      return { subscription: liveSubscription(subscriptions as Subscription[]) ?? null, links: list.links, billable: list.billable_devices };
    },
  );
  const { busy, error, run } = createAction();

  const manage = () => canManage(membershipFor(memberships.data(), params.org)?.role);
  const returnUrl = () => `${window.location.origin}${billingPagePath(params.org)}`;

  const addBilling = () =>
    run("add", async () => {
      const { data: result, error: failure } = await authClient.subscription.upgrade({
        plan: "services",
        referenceId: params.org,
        customerType: "organization",
        successUrl: returnUrl(),
        cancelUrl: returnUrl(),
      });
      if (failure) throw authError(failure);
      if (result?.url) window.location.assign(result.url);
    });

  const managePortal = () =>
    run("portal", async () => {
      const { data: result, error: failure } = await authClient.subscription.billingPortal({
        referenceId: params.org,
        customerType: "organization",
        returnUrl: returnUrl(),
      });
      if (failure) throw authError(failure);
      if (result?.url) window.location.assign(result.url);
    });

  return (
    <>
      <ServicesHead title="Billing" />
      <ServicesShell page="Billing" org={params.org} title="Billing" description="One subscription covers every server this organisation links.">
        <ErrorAlert title="Something went wrong" message={error() ?? (data.error() ? errorMessage(data.error()) : null)} />
        <Show when={data.data()} fallback={<Show when={!data.error()}><LoadingState label="Loading billing" /></Show>}>
          {(current) => {
            const selfHosted = () => current().links.filter((link) => !link.hosted && link.status === "active").length;
            return (
              <>
                <Section
                  title="Subscription"
                  badge={<BillingBadge status={current().subscription?.status ?? "none"} />}
                  description={
                    current().subscription
                      ? "Self-hosted servers are $10 per month each. Hosted devices above the free allowance are metered."
                      : "No subscription yet. Hosted servers are free up to their device allowance; self-hosted servers need one."
                  }
                  footerNote={manage() ? "Payment methods, invoices and cancellation are handled by Stripe." : "Only owners and admins can change billing."}
                  footer={
                    manage() ? (
                      <Show
                        when={current().subscription}
                        fallback={
                          <Button type="button" size="sm" pending={busy() === "add"} disabled={busy() !== null} onClick={() => void addBilling()}>
                            Add billing
                          </Button>
                        }
                      >
                        <Button type="button" variant="outline" size="sm" pending={busy() === "portal"} disabled={busy() !== null} onClick={() => void managePortal()}>
                          Manage billing
                        </Button>
                      </Show>
                    ) : undefined
                  }
                >
                  <DetailList>
                    <Show when={seconds(current().subscription?.trialEnd)}>
                      {(end) => <DetailRow label="Free period ends">{formatDate(end())}</DetailRow>}
                    </Show>
                    <Show when={seconds(current().subscription?.periodEnd)}>
                      {(end) => <DetailRow label={current().subscription?.cancelAtPeriodEnd ? "Ends" : "Renews"}>{formatDate(end())}</DetailRow>}
                    </Show>
                    <DetailRow label="Self-hosted servers">
                      {selfHosted()} active {selfHosted() === 1 ? "link" : "links"}
                      <Show when={selfHosted() > 0}>
                        <Badge variant="outline" class="ml-2">$10 each per month</Badge>
                      </Show>
                    </DetailRow>
                    <DetailRow label="Billable devices">{current().billable}</DetailRow>
                    <DetailRow label="Hosted status">{labelFor(current().links.find((link) => link.hosted)?.billing_status ?? null)}</DetailRow>
                  </DetailList>
                </Section>
              </>
            );
          }}
        </Show>
      </ServicesShell>
    </>
  );
}