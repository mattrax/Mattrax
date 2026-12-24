import { Alert, Button, TriangleAlert } from "@mattrax/ui";
import { useSearchParams } from "@solidjs/router";
import { Show } from "solid-js";
import { AuthShell, ErrorAlert, ServicesHead } from "~/components/services";
import { RequireSession } from "~/components/services/shell";
import { createAction } from "~/lib/actions";
import { hostOf, isServerOrigin } from "~/lib/server-origin";
import { session } from "~/services/auth-client";
import { servicesFetch } from "~/services/client";
import { TENANT_GRANTS_PATH } from "~/services/paths";
import { displayTenantName, isReturnPath, parseTenantId, tenantGrantRedirect } from "~/services/tokens";

const text = (value: unknown) => (typeof value === "string" ? value : Array.isArray(value) && typeof value[0] === "string" ? value[0] : "");

interface GrantRequest {
  readonly server: string;
  readonly tenantId: string;
  readonly name: string;
  readonly returnTo: string;
}

export default function TenantGrantPage() {
  const [search] = useSearchParams();
  const request = (): GrantRequest | null => {
    const server = text(search.server);
    const tenantId = parseTenantId(text(search.tenant_id));
    const name = displayTenantName(text(search.name));
    const returnTo = text(search.return_to);
    if (!isServerOrigin(server) || !tenantId || !name || !isReturnPath(returnTo)) return null;
    return { server: new URL(server).origin, tenantId, name, returnTo };
  };
  const account = () => {
    const current = session();
    return current.status === "signedIn" ? current.user : null;
  };
  const { busy, error, run } = createAction();

  const confirm = (value: GrantRequest) =>
    run("create", async () => {
      const { grant } = await servicesFetch<{ grant: string; expires_at: number }>(TENANT_GRANTS_PATH, {
        method: "POST",
        body: { server: value.server, tenant_id: value.tenantId },
      });
      window.location.assign(tenantGrantRedirect({ server: value.server, returnTo: value.returnTo, grant, tenantId: value.tenantId, name: value.name }));
    });

  return (
    <>
      <ServicesHead title="Create a tenant" />
      <RequireSession>
        <Show
          when={request()}
          fallback={
            <AuthShell title="This request is not valid">
              <Alert tone="destructive" icon={<TriangleAlert />} title="Start again from the server">
                The server did not send a valid address, tenant or return page.
              </Alert>
            </AuthShell>
          }
        >
          {(value) => (
            <AuthShell
              wide
              title={`Create ${value().name} on ${hostOf(value().server)}?`}
              description={
                <>
                  You'll be the tenant's first administrator, signed in as{" "}
                  <span class="font-medium text-foreground">{account()?.email}</span> through Mattrax.
                </>
              }
            >
              <div class="space-y-6">
                <div class="rounded-xl border border-border bg-card p-4 shadow-card">
                  <p class="text-xs text-subtle-foreground">Mattrax server</p>
                  <p class="mt-1 text-base font-semibold tracking-tight break-all">{hostOf(value().server)}</p>
                  <p class="mt-1 text-xs break-all text-muted-foreground">{value().server}</p>
                  <p class="mt-3 text-xs text-subtle-foreground">Tenant</p>
                  <p class="mt-1 text-sm font-medium break-all">{value().name}</p>
                  <p class="mt-1 font-mono text-xs break-all text-muted-foreground">{value().tenantId}</p>
                </div>
                <Show when={account()?.emailVerified === false}>
                  <Alert tone="warning" icon={<TriangleAlert />} title="Verify your email first">
                    Sign in with an email code to verify your address, then try again.
                  </Alert>
                </Show>
                <ErrorAlert title="Could not create the tenant" message={error()} />
                <div class="grid gap-2 sm:grid-cols-2">
                  <Button type="button" variant="outline" size="lg" class="h-10" disabled={busy() !== null} onClick={() => window.location.assign("/services")}>
                    Cancel
                  </Button>
                  <Button type="button" size="lg" class="h-10" pending={busy() === "create"} disabled={busy() !== null} onClick={() => void confirm(value())}>
                    Create tenant
                  </Button>
                </div>
              </div>
            </AuthShell>
          )}
        </Show>
      </RequireSession>
    </>
  );
}