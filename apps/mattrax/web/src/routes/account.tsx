import { Button, NativeSelect } from "@mattrax/ui";
import { createSignal, For, Show } from "solid-js";
import { useNavigate } from "@solidjs/router";
import DashboardShell from "~/components/dashboard-shell";
import { ErrorText, Page, PageHeader, Panel } from "~/components/layout";
import ThemeSwitcher from "~/components/theme-switcher";
import { deleteSession } from "~/lib/api/api";
import { setShell, shell } from "~/lib/ui/shell";
import { dashboardTenants, readLastTenant, rememberTenant } from "~/lib/session/tenants";
import { displayName, signInLabel } from "~/lib/session/identity";

export default function AccountPage() {
  const navigate = useNavigate();
  const [defaultTenant, setDefaultTenant] = createSignal(readLastTenant() ?? "");
  const [error, setError] = createSignal<unknown>(null);
  const [busy, setBusy] = createSignal(false);

  const signOut = async () => {
    setBusy(true);
    try {
      await deleteSession();
      setShell(null);
      navigate("/login", { replace: true });
    } catch (error_) {
      setError(error_);
      setBusy(false);
    }
  };

  return (
    <DashboardShell page="Account">
      <Page>
        <PageHeader
          title="Account"
          description="Who you are signed in as, what you can do, and this device's preferences."
        />
        <ErrorText error={error()} />
        <Show when={shell()}>
          {(current) => (
            <>
              <Panel title="Identity">
                <dl class="grid gap-3 text-sm sm:grid-cols-2">
                  <div>
                    <dt class="text-xs text-muted-foreground">Account</dt>
                    <dd>{displayName(current().session.actor)}</dd>
                  </div>
                  <div>
                    <dt class="text-xs text-muted-foreground">Email</dt>
                    <dd>{current().session.actor.email ?? "Not shared by your provider"}</dd>
                  </div>
                  <div>
                    <dt class="text-xs text-muted-foreground">Sign-in provider</dt>
                    <dd>{signInLabel(current().session.actor, current().mattrax)}</dd>
                    <dd class="break-all font-mono text-xs text-muted-foreground">
                      {current().session.actor.provider}
                    </dd>
                  </div>
                  <div>
                    <dt class="text-xs text-muted-foreground">Subject</dt>
                    <dd class="break-all font-mono text-xs">{current().session.actor.subject}</dd>
                  </div>
                  <div>
                    <dt class="text-xs text-muted-foreground">Access last checked</dt>
                    <dd>{new Date(current().session.claims_checked_at).toLocaleString()}</dd>
                  </div>
                </dl>
                <Show
                  when={
                    current().session.actor.provider === current().mattrax?.identity &&
                    current().servicesUrl
                  }
                >
                  {(services) => (
                    <a
                      class="mt-4 inline-block text-xs underline underline-offset-2"
                      href={`${services()}/services`}
                      target="_blank"
                      rel="noopener"
                    >
                      Manage your Mattrax account
                    </a>
                  )}
                </Show>
              </Panel>

              <Panel
                title="Tenants"
                description="Every tenant your sign-in can reach, with your permissions in each."
              >
                <Show
                  when={current().tenants.length > 0}
                  fallback={
                    <p class="text-sm text-muted-foreground">
                      You don't have access to any tenants yet.
                    </p>
                  }
                >
                  <ul class="divide-y divide-border">
                    <For each={current().tenants}>
                      {(tenant) => (
                        <li class="flex flex-wrap items-center justify-between gap-2 py-2.5 text-sm">
                          <a class="font-medium hover:underline" href={`/t/${tenant.id}`}>
                            {tenant.name}
                          </a>
                          <span class="font-mono text-xs text-muted-foreground">
                            {tenant.permissions.join(", ")}
                          </span>
                        </li>
                      )}
                    </For>
                  </ul>
                </Show>
              </Panel>

              <Panel title="Preferences" description="Stored on this device.">
                <div class="space-y-5">
                  <label class="grid gap-1.5 text-sm">
                    <span class="text-xs font-medium text-foreground/90">Default tenant</span>
                    <NativeSelect
                      class="h-9 max-w-sm"
                      value={defaultTenant()}
                      onChange={(event: Event) => {
                        const id = (event.currentTarget as HTMLSelectElement).value;
                        setDefaultTenant(id);
                        rememberTenant(id);
                      }}
                    >
                      <option value="">First tenant</option>
                      <For each={dashboardTenants(current().tenants)}>
                        {(tenant) => <option value={tenant.id}>{tenant.name}</option>}
                      </For>
                    </NativeSelect>
                  </label>
                  <div class="grid gap-1.5 text-sm">
                    <span class="text-xs font-medium text-foreground/90">Theme</span>
                    <ThemeSwitcher userId={current().session.actor.subject} />
                  </div>
                </div>
              </Panel>

              <div class="flex">
                <Button variant="outline" disabled={busy()} onClick={() => void signOut()}>
                  Sign out
                </Button>
              </div>
            </>
          )}
        </Show>
      </Page>
    </DashboardShell>
  );
}
