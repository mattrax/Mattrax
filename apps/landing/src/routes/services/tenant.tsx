import { Alert, Badge, Button, Card, CardContent, CardDescription, CardHeader, CardTitle, LoadingState, TriangleAlert } from "@mattrax/ui";
import { Meta, Title } from "@solidjs/meta";
import { createSignal, onSettled, Show } from "solid-js";
import SurfaceEdges from "~/components/surface-edges";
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

const badgeFor = (status: string) =>
  status === "active" || status === "trialing" ? "success" : status === "past_due" ? "warning" : "destructive";

/** One self-hosted tenant: status, billing, re-keying and revocation. Rendered on demand, never prerendered. */
export default function ServicesTenantPage() {
  const [tenant, setTenant] = createSignal<TenantDetails | null>(null);
  const [missing, setMissing] = createSignal(false);
  const [busy, setBusy] = createSignal<string | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const [rekey, setRekey] = createSignal<{ code: string; expires_at: number } | null>(null);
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
  const revoke = () => {
    if (!window.confirm("Revoke this tenant's link? Its server loses Services at once, and the subscription ends at the end of the period.")) return;
    run("revoke", async () => {
      await servicesFetch(`${path()}/revoke`, { method: "POST" });
      await load();
    });
  };

  return (
    <>
      <Title>Tenant — Mattrax Services</Title>
      <Meta name="robots" content="noindex, nofollow" />
      <Meta name="referrer" content="no-referrer" />

      <SurfaceEdges />
      <div class="shell page-enter flex justify-center py-14 sm:py-20">
        <div class="w-full max-w-md space-y-4 text-foreground">
          <div class="mb-8 text-center">
            <h1 class="text-2xl font-semibold">Mattrax Services</h1>
            <p class="mt-1 text-sm">
              <a class="text-brand underline-offset-4 hover:underline" href={ACCOUNT_PAGE_PATH}>
                All tenants
              </a>
            </p>
          </div>

          <Show when={!missing()} fallback={<p class="text-center text-sm text-muted-foreground">This tenant does not exist.</p>}>
            <Show when={tenant()} fallback={<Show when={!error()}>{<LoadingState label="Loading the tenant" />}</Show>}>
              {(current) => (
                <>
                  <Card>
                    <CardHeader>
                      <CardTitle class="flex items-center gap-2">
                        {current().tenant_name}
                        <Badge variant={current().status === "active" ? "success" : current().status === "revoked" ? "destructive" : "outline"}>
                          {current().status}
                        </Badge>
                      </CardTitle>
                      <CardDescription class="break-all">{current().server_origin}</CardDescription>
                    </CardHeader>
                    <CardContent>
                      <dl class="space-y-2 text-sm">
                        <div>
                          <dt class="text-xs text-muted-foreground">Link ID</dt>
                          <dd class="font-mono text-xs break-all">{current().link_id}</dd>
                        </div>
                        <div>
                          <dt class="text-xs text-muted-foreground">Key fingerprint</dt>
                          <dd class="font-mono text-xs break-all">{current().fingerprint}</dd>
                        </div>
                        <Show when={current().server_version}>
                          {(version) => (
                            <div>
                              <dt class="text-xs text-muted-foreground">Server version</dt>
                              <dd>{version()}</dd>
                            </div>
                          )}
                        </Show>
                      </dl>
                    </CardContent>
                  </Card>

                  <Show when={current().status === "active"}>
                    <Card>
                      <CardHeader>
                        <CardTitle class="flex items-center gap-2">
                          Billing
                          <Show when={current().subscription}>
                            {(subscription) => <Badge variant={badgeFor(subscription().status)}>{subscription().status.replace("_", " ")}</Badge>}
                          </Show>
                        </CardTitle>
                        <CardDescription>{billingSummary(current())}</CardDescription>
                      </CardHeader>
                      <CardContent class="space-y-2">
                        <Show when={current().can_resubscribe}>
                          <Button type="button" class="w-full" pending={busy() === "checkout"} disabled={busy() !== null} onClick={resubscribe}>
                            Subscribe again
                          </Button>
                        </Show>
                        <Button type="button" variant="outline" class="w-full" pending={busy() === "portal"} disabled={busy() !== null} onClick={openPortal}>
                          Manage billing
                        </Button>
                      </CardContent>
                    </Card>

                    <Card>
                      <CardHeader>
                        <CardTitle>Move to another server</CardTitle>
                        <CardDescription>
                          A one-time code lets another server, or this one after losing its key, take over this link. It keeps its billing and
                          history. The code works for an hour.
                        </CardDescription>
                      </CardHeader>
                      <CardContent class="space-y-3">
                        <Show
                          when={rekey()}
                          fallback={
                            <Button type="button" variant="outline" class="w-full" pending={busy() === "rekey"} disabled={busy() !== null} onClick={createRekeyCode}>
                              Create a re-key code
                            </Button>
                          }
                        >
                          {(issued) => (
                            <div class="space-y-2 text-sm">
                              <p class="text-muted-foreground">Run this on the server that should hold the link. The code is shown once.</p>
                              <pre class="overflow-x-auto rounded-md border border-border bg-surface p-3 font-mono text-xs">
                                mttx services link --rekey {current().link_id} --code {issued().code}
                              </pre>
                              <p class="text-xs text-muted-foreground">
                                Expires at {new Date(issued().expires_at * 1000).toLocaleTimeString()}.
                              </p>
                            </div>
                          )}
                        </Show>
                      </CardContent>
                    </Card>

                    <Card>
                      <CardHeader>
                        <CardTitle>Revoke</CardTitle>
                        <CardDescription>
                          Stops Services for this tenant at once and ends its subscription at the end of the period. A revoked link cannot be
                          restored; the tenant links again to get a new one.
                        </CardDescription>
                      </CardHeader>
                      <CardContent>
                        <Button type="button" variant="destructive" class="w-full" pending={busy() === "revoke"} disabled={busy() !== null} onClick={revoke}>
                          Revoke link
                        </Button>
                      </CardContent>
                    </Card>
                  </Show>
                </>
              )}
            </Show>
          </Show>

          <Show when={error()}>
            {(message) => (
              <Alert tone="destructive" icon={<TriangleAlert />} title="Something went wrong">
                {message()}
              </Alert>
            )}
          </Show>
        </div>
      </div>
    </>
  );
}