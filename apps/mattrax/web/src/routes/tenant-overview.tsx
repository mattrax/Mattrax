import { Button, Alert } from "@mattrax/ui";
import { createEffect, createSignal, For, Show } from "solid-js";
import { useNavigate, useParams } from "@solidjs/router";
import DashboardShell from "~/components/dashboard-shell";
import { EmptyState, ErrorText, Page, PageHeader, Panel } from "~/components/layout";
import ConfirmDialog from "~/components/ui/confirm-dialog";
import CopyValue from "~/components/ui/copy-value";
import { api, isStatus } from "~/lib/api";
import type { TenantDetail, TenantLink } from "~/lib/api";
import { shell } from "~/lib/shell";

function has(detail: TenantDetail, permission: string) {
  return detail.permissions.includes(permission);
}

function linkStatus(link: TenantLink | null) {
  if (!link) return "Not linked";
  return link.status === "active" ? "Linked" : "Revoked";
}

export default function TenantOverviewPage() {
  const params = useParams<{ tenant: string }>();
  const navigate = useNavigate();
  const [detail, setDetail] = createSignal<TenantDetail | undefined>(undefined);
  const [error, setError] = createSignal<unknown>(null);
  const [linking, setLinking] = createSignal(false);
  const [rotateOpen, setRotateOpen] = createSignal(false);
  const [rotating, setRotating] = createSignal(false);
  const [actionError, setActionError] = createSignal<unknown>(null);

  const load = (id: string) => {
    setError(null);
    setDetail(undefined);
    api.tenant(id).then(setDetail, (error_: unknown) => {
      if (isStatus(error_, 401)) navigate(`/login/${encodeURIComponent(id)}`, { replace: true });
      else setError(error_);
    });
  };

  createEffect(
    () => params.tenant,
    (id) => {
      if (id) load(id);
    },
  );

  const linkToServices = async () => {
    setActionError(null);
    setLinking(true);
    try {
      const response = await api.startServiceLink(params.tenant);
      window.location.href = response.approve_url;
    } catch (error_) {
      setActionError(error_);
      setLinking(false);
    }
  };

  const rotate = async () => {
    setActionError(null);
    setRotating(true);
    try {
      const { url } = await api.rotateEnrollmentToken(params.tenant);
      setRotateOpen(false);
      const current = detail();
      if (current) setDetail({ ...current, enrollment_url: url });
    } catch (error_) {
      setActionError(error_);
    } finally {
      setRotating(false);
    }
  };

  return (
    <DashboardShell tenantId={params.tenant} page="Overview">
      <Page>
        <Show
          when={!isStatus(error(), 403, "no-access")}
          fallback={
            <EmptyState
              title="You don't have access to this tenant"
              description="Your sign-in doesn't grant any permission in it. Ask an administrator for access."
            />
          }
        >
          <ErrorText error={error()} />
          <Show
            when={detail()}
            fallback={
              <Show when={!error()}>
                <p class="text-sm text-muted-foreground">Loading…</p>
              </Show>
            }
          >
            {(current) => (
              <>
                <PageHeader
                  title={current().tenant.name}
                  description={
                    <>
                      Tenant ID <CopyValue value={current().tenant.id} label="tenant ID" />
                    </>
                  }
                />
                <For each={current().warnings}>
                  {(warning) => <Alert tone="warning">{warning.message}</Alert>}
                </For>

                <Panel title="Your access" description="What your sign-in can do in this tenant.">
                  <dl class="grid gap-3 text-sm sm:grid-cols-2">
                    <div>
                      <dt class="text-xs text-muted-foreground">Signed in with</dt>
                      <dd class="break-all font-mono text-xs">{current().actor.provider}</dd>
                    </div>
                    <div>
                      <dt class="text-xs text-muted-foreground">Account</dt>
                      <dd>{current().actor.email ?? current().actor.subject}</dd>
                    </div>
                    <div class="sm:col-span-2">
                      <dt class="text-xs text-muted-foreground">Permissions</dt>
                      <dd class="mt-1 flex flex-wrap gap-1.5 font-mono text-xs">
                        <For each={current().permissions}>
                          {(permission) => (
                            <span class="rounded bg-surface px-1.5 py-0.5">{permission}</span>
                          )}
                        </For>
                      </dd>
                    </div>
                  </dl>
                </Panel>

                <Show
                  when={
                    current().link ||
                    (has(current(), "tenants:write") && shell()?.services === "self-hosted")
                  }
                >
                  <Panel
                    title="Mattrax Cloud Services"
                    description="The link that signs this tenant's Apple requests and reports its billing."
                    actions={
                      <Show
                        when={
                          has(current(), "tenants:write") &&
                          current().link?.status !== "active" &&
                          shell()?.services === "self-hosted"
                        }
                      >
                        <Button
                          size="sm"
                          disabled={linking()}
                          onClick={() => void linkToServices()}
                        >
                          {linking() ? "Opening…" : "Link to Cloud Services"}
                        </Button>
                      </Show>
                    }
                  >
                    <p class="text-sm">
                      {linkStatus(current().link)}
                      <Show when={current().link?.billing_status}>
                        {(status) => (
                          <span class="text-muted-foreground"> · billing {status()}</span>
                        )}
                      </Show>
                    </p>
                    <Show when={current().link?.last_error}>
                      {(error_) => (
                        <p class="mt-1 text-xs text-muted-foreground">
                          Last call failed: {error_().message}
                        </p>
                      )}
                    </Show>
                    <Show when={current().link?.billing_url}>
                      {(url) => (
                        <a
                          class="mt-2 inline-block text-xs underline underline-offset-2"
                          href={url()}
                          target="_blank"
                          rel="noopener"
                        >
                          Manage billing
                        </a>
                      )}
                    </Show>
                  </Panel>
                </Show>

                <Show when={has(current(), "devices:manage") && current().enrollment_url}>
                  {(url) => (
                    <Panel
                      title="Enrollment URL"
                      description="Share this URL so people can enroll their own devices. Rotating it stops the old URL working at once."
                      actions={
                        <Button size="sm" variant="outline" onClick={() => setRotateOpen(true)}>
                          Rotate URL
                        </Button>
                      }
                    >
                      <CopyValue value={url()} label="enrollment URL" />
                    </Panel>
                  )}
                </Show>
                <ErrorText error={actionError()} />
              </>
            )}
          </Show>
        </Show>
      </Page>

      <ConfirmDialog
        open={rotateOpen()}
        onOpenChange={setRotateOpen}
        title="Rotate the enrollment URL?"
        description="The current URL stops working immediately. Share the new URL with everyone who enrolls devices."
        confirmLabel="Rotate URL"
        destructive
        pending={rotating()}
        error={actionError()}
        onConfirm={() => void rotate()}
      />
    </DashboardShell>
  );
}
