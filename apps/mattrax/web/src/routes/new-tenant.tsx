import { Alert, Button, Input, cn } from "@mattrax/ui";
import { createSignal, Match, onSettled, Show, Switch } from "solid-js";
import { useNavigate, useSearchParams } from "@solidjs/router";
import DashboardShell from "~/components/dashboard-shell";
import { ErrorText, EmptyState, Field, Page, PageHeader, Panel } from "~/components/layout";
import CopyValue from "~/components/ui/copy-value";
import { createTenant, deploymentConfigYaml, getTenant, isCode } from "~/lib/api/api";
import type { ServicesHealth, SessionInfo, SignInProvider } from "~/lib/api/api";
import { firstSearchValue } from "~/lib/ui/auth";
import { renderGenesisConfig } from "~/lib/genesis/genesis";
import { loadShell, shell } from "~/lib/ui/shell";
import {
  accountGenesis,
  canCreateTenants,
  newTenantId,
  readTenantGrant,
  tenantGrantUrl,
} from "~/lib/creation/creation";
import type { TenantGrant } from "~/lib/creation/creation";
import { rememberTenant } from "~/lib/session/tenants";

function GenesisConfig(props: { tenantId: string }) {
  const [yaml, setYaml] = createSignal<string | undefined>(undefined);
  const [error, setError] = createSignal<unknown>(null);

  onSettled(() => {
    getTenant({ path: { tenant: props.tenantId } })
      .then(async (tenant) => {
        if (!tenant.active_deployment) throw new Error("The tenant has no active deployment yet.");
        return deploymentConfigYaml(props.tenantId, tenant.active_deployment);
      })
      .then((exported) => {
        const rendered = renderGenesisConfig(exported, props.tenantId, window.location.origin);
        if (rendered === null) setError(new Error("The server's configuration has no tenant block."));
        else setYaml(rendered);
      }, setError);
  });

  const download = () => {
    const blob = new Blob([yaml() ?? ""], { type: "application/yaml" });
    const url = URL.createObjectURL(blob);
    const link = document.createElement("a");
    link.href = url;
    link.download = "mattrax.yaml";
    link.click();
    URL.revokeObjectURL(url);
  };

  return (
    <Panel
      title="Your configuration"
      description="Save this as mattrax.yaml in a new Git repository. It grants you administrator access."
      actions={
        <Show when={yaml()}>
          <Button size="sm" variant="outline" onClick={download}>
            Download mattrax.yaml
          </Button>
        </Show>
      }
    >
      <ErrorText error={error()} />
      <Show
        when={yaml()}
        fallback={<p class="text-xs text-muted-foreground">Loading configuration…</p>}
      >
        {(text) => (
          <div class="space-y-3">
            <pre
              class={cn(
                "max-h-96 overflow-auto rounded-md bg-surface p-3 font-mono text-xs leading-5 text-foreground",
              )}
            >
              {text()}
            </pre>
            <div class="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
              Tenant ID <CopyValue value={props.tenantId} label="tenant ID" />
            </div>
            <Button as="a" size="sm" href={`/t/${props.tenantId}`}>
              Open tenant
            </Button>
            <p class="text-xs leading-5 text-muted-foreground">
              Then sign in with <code class="font-mono">mttx auth login</code> and check the file
              with <code class="font-mono">mttx validate</code>.
            </p>
          </div>
        )}
      </Show>
    </Panel>
  );
}

const PENDING_KEY = "mattrax.pending-tenant";

function creationError(error: unknown): Error {
  if (isCode(error, "invalid-grant"))
    return new Error("Mattrax Cloud Services' confirmation was not accepted. Start again.");
  if (isCode(error, "tenant-id-taken"))
    return new Error("That tenant ID belongs to someone else. Start again.");
  if (isCode(error, "tenant-creation-off"))
    return new Error("This server no longer lets you create tenants.");
  if (isCode(error, "creator-not-allowed"))
    return new Error(
      "Your Mattrax account isn't allowed to create tenants on this server. Ask the server's operator to add mattrax:email=<your email> to MATTRAX_TENANT_CREATORS.",
    );
  return error instanceof Error ? error : new Error("Something went wrong. Try again.");
}

function ServicesNotice(props: { health: ServicesHealth }) {
  return (
    <Show when={props.health.state === "disconnected"}>
      <Alert tone="warning">
        This server isn't connected to Mattrax Cloud Services right now, so Mattrax can't create a
        new tenant until it reconnects.
      </Alert>
    </Show>
  );
}

function ContinueWithMattrax(props: {
  services: string | null;
  health: ServicesHealth;
  open: boolean;
}) {
  const navigate = useNavigate();
  const [name, setName] = createSignal("");
  const [error, setError] = createSignal<unknown>(null);
  const [busy, setBusy] = createSignal(false);

  const create = async (grant: TenantGrant) => {
    const pending = sessionStorage.getItem(PENDING_KEY);
    sessionStorage.removeItem(PENDING_KEY);
    setName(grant.name);
    if (pending !== grant.tenantId) {
      setError(new Error("This confirmation wasn't started from this browser tab. Start again."));
      return;
    }
    setBusy(true);
    try {
      const tenant = await createTenant({
        body: { tenant_id: grant.tenantId, name: grant.name, grant: grant.grant },
      });
      rememberTenant(tenant.id);
      await loadShell();
      navigate(`/new?tenant=${tenant.id}`, { replace: true });
    } catch (error_) {
      setError(creationError(error_));
      setBusy(false);
    }
  };

  onSettled(() => {
    const grant = readTenantGrant(window.location.hash);
    if (!grant) return;
    history.replaceState(history.state, "", window.location.pathname + window.location.search);
    void create(grant);
  });

  const submit = (event: SubmitEvent) => {
    event.preventDefault();
    setError(null);
    const trimmed = name().trim();
    if (!trimmed) {
      setError(new Error("Enter a tenant name."));
      return;
    }
    const serverKey = props.health.key_id;
    if (!props.services || !serverKey) {
      setError(new Error("Mattrax Cloud Services isn't available on this server."));
      return;
    }
    const tenantId = newTenantId();
    sessionStorage.setItem(PENDING_KEY, tenantId);
    setBusy(true);
    window.location.assign(
      tenantGrantUrl({
        services: props.services,
        serverKey,
        tenantId,
        name: trimmed,
      }),
    );
  };

  return (
    <Panel
      title="Create a tenant"
      description="A tenant is one organisation's devices, configuration and deployments. Mattrax asks you to confirm, then makes you its first administrator."
    >
      <form class="space-y-4" novalidate onSubmit={submit}>
        <ServicesNotice health={props.health} />
        <Show when={!props.open}>
          <Alert tone="warning">
            This works only if the server's operator named your Mattrax account in
            MATTRAX_TENANT_CREATORS.
          </Alert>
        </Show>
        <Field label="Tenant name">
          <Input
            class="h-9"
            value={name()}
            placeholder="Acme Operations"
            autocomplete="organization"
            onInput={(event) => setName(event.currentTarget.value)}
          />
        </Field>
        <ErrorText error={error()} />
        <div class="flex flex-wrap items-center gap-3 border-t border-border pt-4">
          <Button type="submit" disabled={busy()}>
            {busy() ? "Creating…" : "Continue with Mattrax"}
          </Button>
        </div>
      </form>
    </Panel>
  );
}

function CreateWithSecret(props: { session: SessionInfo; mattrax: SignInProvider | null }) {
  const navigate = useNavigate();
  const [name, setName] = createSignal("");
  const [secret, setSecret] = createSignal("");
  const [error, setError] = createSignal<unknown>(null);
  const [busy, setBusy] = createSignal(false);
  const mattraxAccount = () => props.mattrax?.identity === props.session.actor.provider;

  const create = async (trimmed: string) => {
    const tenantId = newTenantId();
    setBusy(true);
    try {
      const tenant = await createTenant({
        body: {
          tenant_id: tenantId,
          name: trimmed,
          setup_secret: secret().trim(),
          config: accountGenesis(tenantId, trimmed, props.session.actor.subject),
        },
      });
      rememberTenant(tenant.id);
      await loadShell();
      navigate(`/new?tenant=${tenant.id}`, { replace: true });
    } catch (error_) {
      setError(
        isCode(error_, "invalid-grant")
          ? new Error("That isn't this server's setup secret.")
          : creationError(error_),
      );
      setBusy(false);
    }
  };

  const submit = (event: SubmitEvent) => {
    event.preventDefault();
    setError(null);
    const trimmed = name().trim();
    if (!trimmed || !secret().trim()) {
      setError(new Error("Enter a tenant name and the setup secret."));
      return;
    }
    void create(trimmed);
  };

  return (
    <Show
      when={mattraxAccount()}
      fallback={
        <Panel
          title="Create a tenant with mttx"
          description="This server creates tenants with its setup secret."
        >
          <p class="text-sm text-muted-foreground">
            In a new Git repository, run{" "}
            <code class="font-mono text-xs">
              mttx init --server {window.location.origin} --secret &lt;setup secret&gt;
            </code>
            . It writes <code class="font-mono text-xs">mattrax.yaml</code>, creates the tenant and
            signs you in.
          </p>
        </Panel>
      }
    >
      <Panel
        title="Create a tenant with the setup secret"
        description="Enter the setup secret from the server's operator. Your Mattrax account becomes the tenant's first administrator."
      >
        <form class="space-y-4" novalidate onSubmit={submit}>
          <Field label="Tenant name">
            <Input
              class="h-9"
              value={name()}
              placeholder="Acme Operations"
              autocomplete="organization"
              onInput={(event) => setName(event.currentTarget.value)}
            />
          </Field>
          <Field label="Setup secret">
            <Input
              class="h-9"
              type="password"
              value={secret()}
              autocomplete="off"
              onInput={(event) => setSecret(event.currentTarget.value)}
            />
          </Field>
          <ErrorText error={error()} />
          <div class="flex flex-wrap items-center gap-3 border-t border-border pt-4">
            <Button type="submit" disabled={busy()}>
              {busy() ? "Creating…" : "Create tenant"}
            </Button>
          </div>
        </form>
      </Panel>
    </Show>
  );
}

export default function NewTenantPage() {
  const [searchParams] = useSearchParams();
  const created = () => firstSearchValue(searchParams.tenant);

  return (
    <DashboardShell page="Create tenant">
      <Page>
        <PageHeader
          title={created() ? "Tenant created" : "Create tenant"}
          description={
            created()
              ? "Your tenant is ready. Save its configuration to manage it from Git."
              : "Create a tenant with you as its first administrator."
          }
        />
        <Show
          when={created()}
          fallback={
            <Show when={shell()}>
              {(current) => (
                <Switch>
                  <Match when={canCreateTenants(current().tenantCreation)}>
                    <div class="grid gap-6">
                      <Show when={current().tenantCreation.services}>
                        <ContinueWithMattrax
                          services={current().servicesUrl}
                          health={current().services}
                          open={current().tenantCreation.any_account}
                        />
                      </Show>
                      <Show when={current().tenantCreation.secret}>
                        <CreateWithSecret session={current().session} mattrax={current().mattrax} />
                      </Show>
                    </div>
                  </Match>
                  <Match when={true}>
                    <EmptyState
                      title="This server doesn't create tenants"
                      description="Tenant creation is off because MATTRAX_TENANT_CREATORS is none. The server's operator turns it on by setting it to a setup secret (secret:…, from mttx setup-secret), to services, or to mattrax:email=<address>."
                    />
                  </Match>
                </Switch>
              )}
            </Show>
          }
        >
          {(id) => <GenesisConfig tenantId={id()} />}
        </Show>
      </Page>
    </DashboardShell>
  );
}
