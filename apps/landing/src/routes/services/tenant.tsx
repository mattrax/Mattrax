import {
  ArrowUpRight,
  Button,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  LoadingState,
} from "@mattrax/ui";
import { createSignal, onSettled, Show } from "solid-js";
import {
  BillingBadge,
  CommandBlock,
  DetailList,
  DetailRow,
  ErrorAlert,
  LinkStatusBadge,
  Section,
  ServicesHead,
  ServicesShell,
} from "~/components/services";
import { errorMessage, formatDate, redirectToLogin, ServicesError, servicesFetch } from "~/services/client";
import { ACCOUNT_PAGE_PATH, ACCOUNT_PORTAL_PATH, ACCOUNT_TENANTS_PATH } from "~/services/paths";

interface TenantDetails {
  readonly link_id: string;
  readonly tenant_name: string;
  readonly server_origin: string;
  readonly status: "pending" | "active" | "revoked";
  readonly billing_status: string;
  readonly local_tenant_id: string;
  readonly server_version: string | null;
  readonly fingerprint: string;
  readonly subscription: {
    readonly status: string;
    readonly free_until: number | null;
    readonly current_period_end: number | null;
    readonly cancel_at_period_end: boolean;
  } | null;
  readonly can_resubscribe: boolean;
  readonly rekey_code_expires_at: number | null;
}

/** "Free until", never "trial": the free period is part of the price. */
function billingSummary(tenant: TenantDetails): string {
  const subscription = tenant.subscription;
  if (!subscription) return "No subscription. Services are paused for this tenant.";
  const end = subscription.current_period_end ? formatDate(subscription.current_period_end) : null;
  switch (subscription.status) {
    case "trialing":
      return subscription.free_until ? `Free until ${formatDate(subscription.free_until)}, then $10 per month.` : "Free for now.";
    case "active":
      if (subscription.cancel_at_period_end) return end ? `Ends on ${end}.` : "Ends at the end of the period.";
      return end ? `$10 per month. Renews on ${end}.` : "$10 per month.";
    case "past_due":
      return "Payment failed. Stripe is retrying; update the payment method to keep Services running.";
    case "unpaid":
      return "Unpaid. Pay the open invoice in the billing portal to restore Services.";
    default:
      return "No active subscription. Services are paused for this tenant.";
  }
}

const hostOf = (origin: string) => {
  try {
    return new URL(origin).host;
  } catch {
    return origin;
  }
};

/** One self-hosted tenant: status, billing, re-keying and revocation. Rendered on demand, never prerendered. */
export default function ServicesTenantPage() {
  const [tenant, setTenant] = createSignal<TenantDetails | null>(null);
  const [missing, setMissing] = createSignal(false);
  const [busy, setBusy] = createSignal<string | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const [rekey, setRekey] = createSignal<{ code: string; expires_at: number } | null>(null);
  const [confirmRevoke, setConfirmRevoke] = createSignal(false);
  const linkId = () => window.location.pathname.split("/").pop() ?? "";
  const path = () => `${ACCOUNT_TENANTS_PATH}/${encodeURIComponent(linkId())}`;

  const load = async () => {
    try {
      setTenant(await servicesFetch<TenantDetails>(path()));
    } catch (error_) {
      if (error_ instanceof ServicesError && error_.status === 401) return redirectToLogin();
      if (error_ instanceof ServicesError && error_.status === 404) return setMissing(true);
      setError(errorMessage(error_));
    }
  };
  onSettled(() => void load());

  const run = (name: string, action: () => Promise<void>) => {
    if (busy()) return;
    setBusy(name);
    setError(null);
    void action()
      .catch((error_: unknown) => setError(errorMessage(error_)))
      .finally(() => setBusy(null));
  };

  const openPortal = () =>
    run("portal", async () => {
      window.location.assign((await servicesFetch<{ url: string }>(ACCOUNT_PORTAL_PATH, { method: "POST" })).url);
    });
  const resubscribe = () =>
    run("checkout", async () => {
      window.location.assign((await servicesFetch<{ checkout_url: string }>(`${path()}/checkout`, { method: "POST" })).checkout_url);
    });
  const createRekeyCode = () =>
    run("rekey", async () => {
      setRekey(await servicesFetch<{ code: string; expires_at: number }>(`${path()}/rekey-code`, { method: "POST" }));
    });
  const revoke = () =>
    run("revoke", async () => {
      await servicesFetch(`${path()}/revoke`, { method: "POST" });
      setConfirmRevoke(false);
      setRekey(null);
      await load();
    });

  return (
    <>
      <ServicesHead title={tenant()?.tenant_name ?? "Tenant"} />
      <Show
        when={!missing()}
        fallback={
          <ServicesShell
            breadcrumbs={[{ label: "Tenants", href: ACCOUNT_PAGE_PATH }, { label: "Not found" }]}
            title="Tenant not found"
            description="It does not exist or belongs to another account."
          >
            <Button as="a" href={ACCOUNT_PAGE_PATH} variant="outline" size="sm">
              Back to tenants
            </Button>
          </ServicesShell>
        }
      >
        <Show
          when={tenant()}
          fallback={
            <ServicesShell breadcrumbs={[{ label: "Tenants", href: ACCOUNT_PAGE_PATH }]} title="Tenant">
              <Show when={error()} fallback={<LoadingState label="Loading the tenant" />}>
                <ErrorAlert title="Could not load the tenant" message={error()} />
              </Show>
            </ServicesShell>
          }
        >
          {(current) => (
            <ServicesShell
              breadcrumbs={[{ label: "Tenants", href: ACCOUNT_PAGE_PATH }, { label: current().tenant_name }]}
              title={
                <>
                  <span class="min-w-0 break-words">{current().tenant_name}</span>
                  <LinkStatusBadge status={current().status} />
                </>
              }
              description={
                <a
                  href={current().server_origin}
                  target="_blank"
                  rel="noreferrer"
                  class="inline-flex items-center gap-1 hover:text-foreground"
                >
                  {hostOf(current().server_origin)}
                  <ArrowUpRight class="size-3.5" />
                </a>
              }
            >
              <ErrorAlert title="Something went wrong" message={error()} />

              <Show when={current().status === "revoked"}>
                <Section
                  title="This link is revoked"
                  description="The server no longer gets push certificates or email from Mattrax Services. A revoked link cannot be restored; run mttx services link on the server to create a new one."
                >
                  <CommandBlock command="mttx services link" />
                </Section>
              </Show>

              <Section title="Server" description="The Mattrax server this link belongs to. Its key signs every request it makes.">
                <DetailList>
                  <DetailRow label="Address" copy={current().server_origin}>
                    {current().server_origin}
                  </DetailRow>
                  <DetailRow label="Key fingerprint" mono copy={current().fingerprint}>
                    {current().fingerprint}
                  </DetailRow>
                  <DetailRow label="Link ID" mono copy={current().link_id}>
                    {current().link_id}
                  </DetailRow>
                  <Show when={current().server_version}>
                    {(version) => <DetailRow label="Server version">{version()}</DetailRow>}
                  </Show>
                </DetailList>
              </Section>

              <Show when={current().status === "active"}>
                <Section
                  title="Billing"
                  badge={<BillingBadge status={current().subscription?.status ?? "none"} />}
                  description={billingSummary(current())}
                  footerNote="Payment methods, invoices and cancellation are handled by Stripe."
                  footer={
                    <>
                      <Show when={current().can_resubscribe}>
                        <Button type="button" size="sm" pending={busy() === "checkout"} disabled={busy() !== null} onClick={resubscribe}>
                          Subscribe again
                        </Button>
                      </Show>
                      <Button type="button" variant="outline" size="sm" pending={busy() === "portal"} disabled={busy() !== null} onClick={openPortal}>
                        Manage billing
                        <ArrowUpRight class="size-3.5" />
                      </Button>
                    </>
                  }
                />

                <Section
                  title="Move to another server"
                  description="A one-time code lets another server, or this one after losing its key, take over this link. Billing and history stay with the link."
                  footerNote={rekey() ? undefined : "The code works for an hour and is shown once."}
                  footer={
                    rekey() ? undefined : (
                      <Button type="button" variant="outline" size="sm" pending={busy() === "rekey"} disabled={busy() !== null} onClick={createRekeyCode}>
                        Create a re-key code
                      </Button>
                    )
                  }
                >
                  <Show when={rekey()}>
                    {(issued) => (
                      <div class="page-enter space-y-2">
                        <p class="text-sm text-muted-foreground">
                          Run this on the server that should hold the link. It expires at{" "}
                          {new Date(issued().expires_at * 1000).toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" })}.
                        </p>
                        <CommandBlock command={`mttx services link --rekey ${current().link_id} --code ${issued().code}`} />
                      </div>
                    )}
                  </Show>
                </Section>

                <Section
                  danger
                  title="Revoke link"
                  description="Stops Services for this tenant at once and ends its subscription at the end of the period. The server can no longer sign in its administrators by email or renew its Apple push certificate."
                  footerNote="This cannot be undone."
                  footer={
                    <Button type="button" variant="destructive" size="sm" disabled={busy() !== null} onClick={() => setConfirmRevoke(true)}>
                      Revoke link
                    </Button>
                  }
                />
              </Show>

              <Dialog open={confirmRevoke()} onOpenChange={(open: boolean) => setConfirmRevoke(open)}>
                <DialogContent class="max-w-md">
                  <DialogHeader>
                    <DialogTitle>Revoke {current().tenant_name}?</DialogTitle>
                    <DialogDescription>
                      {hostOf(current().server_origin)} loses Mattrax Services immediately. To use them again, the server
                      links again and gets a new link.
                    </DialogDescription>
                  </DialogHeader>
                  <DialogFooter>
                    <Button type="button" variant="outline" disabled={busy() === "revoke"} onClick={() => setConfirmRevoke(false)}>
                      Cancel
                    </Button>
                    <Button type="button" variant="destructive" pending={busy() === "revoke"} onClick={revoke}>
                      Revoke link
                    </Button>
                  </DialogFooter>
                </DialogContent>
              </Dialog>
            </ServicesShell>
          )}
        </Show>
      </Show>
    </>
  );
}