import { Button, Input, cn } from "@mattrax/ui";
import { createSignal, onSettled, Show } from "solid-js";
import { useNavigate, useSearchParams } from "@solidjs/router";
import DashboardShell from "~/components/dashboard-shell";
import { ErrorText, EmptyState, Field, Page, PageHeader, Panel } from "~/components/layout";
import CopyValue from "~/components/ui/copy-value";
import { api, isStatus } from "~/lib/api";
import { firstSearchValue } from "~/lib/auth";
import { renderGenesisConfig } from "~/lib/genesis";
import { loadShell, shell } from "~/lib/shell";
import { newUlid } from "~/lib/ulid";
import { rememberTenant } from "~/lib/tenants";

function GenesisConfig(props: { tenantId: string }) {
  const [yaml, setYaml] = createSignal<string | undefined>(undefined);
  const [error, setError] = createSignal<unknown>(null);

  onSettled(() => {
    api.genesisYaml(props.tenantId).then((exported) => {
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

function CreateTenantForm() {
  const navigate = useNavigate();
  const [name, setName] = createSignal("");
  const [tenantId, setTenantId] = createSignal(newUlid());
  const [error, setError] = createSignal<unknown>(null);
  const [busy, setBusy] = createSignal(false);

  const submit = async (event: SubmitEvent) => {
    event.preventDefault();
    setError(null);
    const trimmed = name().trim();
    if (!trimmed) {
      setError(new Error("Enter a tenant name."));
      return;
    }
    setBusy(true);
    try {
      const id = tenantId();
      const result = await api.createTenant({
        tenant_id: id,
        name: trimmed,
        return_to: `/new?tenant=${id}`,
      });
      if (result.status === "awaiting_approval") {
        window.location.href = result.approve_url;
        return;
      }
      rememberTenant(result.tenant.id);
      await loadShell();
      navigate(`/new?tenant=${result.tenant.id}`);
    } catch (error_) {
      if (isStatus(error_, 409, "tenant-id-taken")) {
        setTenantId(newUlid());
        setError(
          new Error(
            "That tenant ID was just taken. Submit again to create the tenant with a new ID.",
          ),
        );
      } else {
        setError(error_);
      }
    } finally {
      setBusy(false);
    }
  };

  return (
    <Panel
      title="Create a tenant"
      description="A tenant is one organisation's devices, configuration and deployments."
    >
      <form class="space-y-4" novalidate onSubmit={(event) => void submit(event)}>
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
            {busy() ? "Creating…" : "Create tenant"}
          </Button>
        </div>
      </form>
    </Panel>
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
          when={shell()?.session.can_create_tenants !== false}
          fallback={
            <EmptyState
              title="You can't create tenants"
              description="Only administrators of this server can create tenants. Ask one to create a tenant for you."
            />
          }
        >
          <Show when={created()} fallback={<CreateTenantForm />}>
            {(id) => <GenesisConfig tenantId={id()} />}
          </Show>
        </Show>
      </Page>
    </DashboardShell>
  );
}
