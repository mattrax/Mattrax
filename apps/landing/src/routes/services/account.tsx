import { Badge, Button, Card, CardContent, CardDescription, CardHeader, CardTitle, LoadingState } from "@mattrax/ui";
import { Meta, Title } from "@solidjs/meta";
import { createSignal, For, onSettled, Show } from "solid-js";
import SurfaceEdges from "~/components/surface-edges";
import { redirectToLogin, ServicesError, servicesFetch } from "~/services/client";
import { ACCOUNT_PATH, ACCOUNT_TENANTS_PATH, AUTH_LOGOUT_PATH, LOGIN_PAGE_PATH, tenantPagePath } from "~/services/paths";

interface Account {
  readonly id: string;
  readonly email: string;
}

interface TenantSummary {
  readonly link_id: string;
  readonly tenant_name: string;
  readonly server_origin: string;
  readonly status: "pending" | "active" | "revoked";
  readonly billing_status: string;
}

/** The signed-in Services account and its tenants. Rendered on demand, never prerendered. */
export default function ServicesAccountPage() {
  const [account, setAccount] = createSignal<Account | null>(null);
  const [tenants, setTenants] = createSignal<readonly TenantSummary[]>([]);
  const [failed, setFailed] = createSignal(false);
  const [busy, setBusy] = createSignal(false);

  onSettled(() => {
    void Promise.all([servicesFetch<Account>(ACCOUNT_PATH), servicesFetch<{ tenants: TenantSummary[] }>(ACCOUNT_TENANTS_PATH)])
      .then(([current, list]) => {
        setTenants(list.tenants);
        setAccount(current);
      })
      .catch((error: unknown) => {
        if (error instanceof ServicesError && error.status === 401) return redirectToLogin();
        setFailed(true);
      });
  });

  const logout = async () => {
    setBusy(true);
    try {
      await fetch(AUTH_LOGOUT_PATH, { method: "POST" });
    } finally {
      window.location.replace(LOGIN_PAGE_PATH);
    }
  };

  return (
    <>
      <Title>Account — Mattrax Services</Title>
      <Meta name="robots" content="noindex, nofollow" />
      <Meta name="referrer" content="no-referrer" />

      <SurfaceEdges />
      <div class="shell page-enter flex justify-center py-14 sm:py-20">
        <div class="w-full max-w-md space-y-4 text-foreground">
          <div class="mb-8 text-center">
            <h1 class="text-2xl font-semibold">Mattrax Services</h1>
          </div>

          <Show
            when={account()}
            fallback={
              <Show when={failed()} fallback={<LoadingState label="Loading your account" />}>
                <p role="alert" class="text-center text-sm text-destructive">
                  Could not load your account. Reload the page to try again.
                </p>
              </Show>
            }
          >
            {(current) => (
              <>
                <Card>
                  <CardHeader>
                    <CardTitle>Tenants</CardTitle>
                    <CardDescription>
                      <Show when={tenants().length > 0} fallback={<>Link a tenant with <code>mttx services link</code> on its server.</>}>
                        Self-hosted tenants linked to this account.
                      </Show>
                    </CardDescription>
                  </CardHeader>
                  <Show when={tenants().length > 0}>
                    <CardContent>
                      <ul class="divide-y divide-border">
                        <For each={tenants()}>
                          {(tenant) => (
                            <li>
                              <a class="flex items-center justify-between gap-3 py-2 hover:text-brand" href={tenantPagePath(tenant.link_id)}>
                                <span class="min-w-0">
                                  <span class="block truncate text-sm font-medium">{tenant.tenant_name}</span>
                                  <span class="block truncate text-xs text-muted-foreground">{tenant.server_origin}</span>
                                </span>
                                <Badge variant={tenant.status === "active" ? "success" : tenant.status === "revoked" ? "destructive" : "outline"}>
                                  {tenant.status}
                                </Badge>
                              </a>
                            </li>
                          )}
                        </For>
                      </ul>
                    </CardContent>
                  </Show>
                </Card>
                <Card>
                  <CardHeader>
                    <CardTitle>Account</CardTitle>
                    <CardDescription>Signed in as {current().email}</CardDescription>
                  </CardHeader>
                  <CardContent>
                    <Button type="button" variant="outline" class="w-full" pending={busy()} disabled={busy()} onClick={() => void logout()}>
                      Sign out
                    </Button>
                  </CardContent>
                </Card>
              </>
            )}
          </Show>
        </div>
      </div>
    </>
  );
}