import { ArrowUpRight, Button, ChevronRight, EmptyState, LoadingState, Server } from "@mattrax/ui";
import { createSignal, For, onSettled, Show } from "solid-js";
import { BillingBadge, CommandBlock, ErrorAlert, LinkStatusBadge, Section, ServicesHead, ServicesShell } from "~/components/services";
import { errorMessage, redirectToLogin, ServicesError, servicesFetch } from "~/services/client";
import { ACCOUNT_PATH, ACCOUNT_PORTAL_PATH, ACCOUNT_TENANTS_PATH, AUTH_LOGOUT_PATH, LOGIN_PAGE_PATH, tenantPagePath } from "~/services/paths";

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

const hostOf = (origin: string) => {
  try {
    return new URL(origin).host;
  } catch {
    return origin;
  }
};

/** The signed-in Services account and its tenants. Rendered on demand, never prerendered. */
export default function ServicesAccountPage() {
  const [account, setAccount] = createSignal<Account | null>(null);
  const [tenants, setTenants] = createSignal<readonly TenantSummary[]>([]);
  const [failed, setFailed] = createSignal(false);
  const [busy, setBusy] = createSignal<"logout" | "portal" | null>(null);
  const [error, setError] = createSignal<string | null>(null);

  onSettled(() => {
    void Promise.all([servicesFetch<Account>(ACCOUNT_PATH), servicesFetch<{ tenants: TenantSummary[] }>(ACCOUNT_TENANTS_PATH)])
      .then(([current, list]) => {
        setTenants(list.tenants);
        setAccount(current);
      })
      .catch((error_: unknown) => {
        if (error_ instanceof ServicesError && error_.status === 401) return redirectToLogin();
        setFailed(true);
      });
  });

  const logout = async () => {
    setBusy("logout");
    try {
      await fetch(AUTH_LOGOUT_PATH, { method: "POST" });
    } finally {
      window.location.replace(LOGIN_PAGE_PATH);
    }
  };

  const openPortal = async () => {
    setBusy("portal");
    setError(null);
    try {
      window.location.assign((await servicesFetch<{ url: string }>(ACCOUNT_PORTAL_PATH, { method: "POST" })).url);
    } catch (error_) {
      setError(errorMessage(error_));
      setBusy(null);
    }
  };

  return (
    <>
      <ServicesHead title="Tenants" />
      <Show
        when={account()}
        fallback={
          <ServicesShell title="Tenants">
            <Show when={failed()} fallback={<LoadingState label="Loading your account" />}>
              <ErrorAlert title="Could not load your account" message="Reload the page to try again." />
            </Show>
          </ServicesShell>
        }
      >
        {(current) => (
          <ServicesShell
            title="Tenants"
            description={
              <>
                Self-hosted servers linked to <span class="font-medium text-foreground">{current().email}</span>
              </>
            }
            actions={
              <Button type="button" variant="ghost" size="sm" pending={busy() === "logout"} disabled={busy() !== null} onClick={() => void logout()}>
                Sign out
              </Button>
            }
          >
            <ErrorAlert title="Something went wrong" message={error()} />

            <Show
              when={tenants().length > 0}
              fallback={
                <EmptyState
                  icon={<Server />}
                  title="No linked servers yet"
                  description={
                    <div class="space-y-3">
                      <p>Run this on your Mattrax server, then approve the request it opens.</p>
                      <CommandBlock command="mttx services link" />
                    </div>
                  }
                />
              }
            >
              <ul class="divide-y divide-border overflow-hidden rounded-xl border border-border bg-card shadow-card">
                <For each={tenants()}>
                  {(tenant) => (
                    <li>
                      <a
                        class="group flex items-center gap-4 px-5 py-4 outline-none transition-colors hover:bg-hover focus-visible:bg-hover"
                        href={tenantPagePath(tenant.link_id)}
                      >
                        <span class="flex size-9 shrink-0 items-center justify-center rounded-lg border border-border bg-surface text-muted-foreground">
                          <Server class="size-4" />
                        </span>
                        <span class="min-w-0 flex-1">
                          <span class="block truncate text-sm font-medium text-foreground">{tenant.tenant_name}</span>
                          <span class="block truncate text-xs text-muted-foreground">{hostOf(tenant.server_origin)}</span>
                        </span>
                        <span class="hidden shrink-0 items-center gap-2 sm:flex">
                          <Show when={tenant.status === "active"}>
                            <BillingBadge status={tenant.billing_status} />
                          </Show>
                          <LinkStatusBadge status={tenant.status} />
                        </span>
                        <ChevronRight class="size-4 shrink-0 text-subtle-foreground transition-transform group-hover:translate-x-0.5" />
                      </a>
                    </li>
                  )}
                </For>
              </ul>
            </Show>

            <Show when={tenants().length > 0}>
            <Section
              title="Billing"
              description="One Stripe customer pays for every tenant on this account. Each tenant has its own $10 monthly subscription."
              footerNote="Payment methods, invoices and receipts."
              footer={
                <Button type="button" variant="outline" size="sm" pending={busy() === "portal"} disabled={busy() !== null} onClick={() => void openPortal()}>
                  Open billing portal
                  <ArrowUpRight class="size-3.5" />
                </Button>
              }
            />
            </Show>
          </ServicesShell>
        )}
      </Show>
    </>
  );
}