import { useParams } from "@solidjs/router";
import { Title } from "@solidjs/meta";
import { QueryClientProvider, useQuery, useQueryClient } from "@tanstack/solid-query";
import { createMemo, createSignal, For, Show } from "solid-js";
import { Badge, Button, LoadingState } from "@mattrax/ui";
import type {
  SelfServiceApplication,
  SelfServiceScript,
} from "@mattrax/enterprise-domain/client";
import { CommandIcon, MonitorSmartphone, ShieldCheck, Sparkles } from "~/components/ui/app-icons";
import { ApprovalRequiredError, approvalRetryFor } from "~/lib/approval-retry";
import { authClient } from "~/lib/auth";
import { errorMessage, raisedFailure } from "~/lib/errors";
import { enterprise } from "~/lib/enterprise/clients";
import { enterpriseKeys } from "~/lib/enterprise/keys";
import { enterpriseQueries } from "~/lib/enterprise/queries";
import { queryClient } from "~/lib/query-client";
import {
  selfServiceEntryCopy,
  selfServicePlatformLabel,
  selfServiceSignInHref,
} from "~/lib/self-service-entry";
import { cn } from "~/lib/utils";

/**
 * The first-class end-user Self Service portal.
 *
 * Unlike the dashboard page under `/t/:tenantId`, this route is addressed by the
 * tenant's published slug and does not require membership: the API resolves the
 * signed-in account to one directory person and returns only that person's
 * devices and published items. Authentication remains the ordinary session
 * (passkey or the tenant's SSO); a signed-out visitor is asked to sign in and
 * returned here.
 */
export default function SelfServiceEntryRoute() {
  const params = useParams<{ tenantSlug: string }>();
  const session = authClient.useSession();

  return (
    <QueryClientProvider client={queryClient}>
      <SelfServiceEntryPage tenantSlug={params.tenantSlug ?? ""} session={session} />
    </QueryClientProvider>
  );
}

type SessionView = {
  readonly data?: { readonly user?: { readonly id?: string } };
  readonly isPending: boolean;
};

/**
 * Exported with explicit seams so a render test can mount the real component
 * without replacing modules. The route wrapper supplies the router params and
 * session; production uses the shared enterprise query helpers.
 */
export function SelfServiceEntryPage(props: {
  readonly tenantSlug: string;
  readonly session: () => SessionView;
}) {
  const qc = useQueryClient();
  const signedIn = () => Boolean(props.session().data?.user);
  const tenantSlug = () => props.tenantSlug;
  const accountId = () => props.session().data?.user?.id ?? "";

  // The query options are enabled on the client only: the session resolves
  // after hydration and this is not a shared-cache surface.
  const entry = useQuery(() =>
    enterpriseQueries.selfServiceEntry(signedIn() ? tenantSlug() : "", accountId()),
  );
  const refetch = () =>
    qc.invalidateQueries({
      queryKey: enterpriseKeys.selfServiceEntry(tenantSlug(), accountId()),
    });

  const [deviceId, setDeviceId] = createSignal("");
  const [pending, setPending] = createSignal<string | null>(null);
  const [notice, setNotice] = createSignal<{ kind: "success" | "error"; text: string } | null>(null);
  // Declare the approval state before the query that reads it: a signal used
  // by a query accessor must exist before the accessor is created.
  const [approval, setApproval] = createSignal<{
    requestId: string;
    status: "pending" | "approved";
  } | null>(null);

  const approvalStatus = useQuery(() => ({
    ...enterpriseQueries.selfServiceEntryApproval(tenantSlug(), approval()?.requestId ?? ""),
    refetchInterval: approval() ? 5_000 : false,
  }));

  const data = () => entry.data;
  const devices = () => data()?.devices ?? [];
  const selectedDevice = createMemo(() => {
    const chosen = devices().find((device) => device.id === deviceId());

    return chosen ?? devices().find((device) => device.status === "enrolled") ?? devices()[0];
  });
  const capability = createMemo(() =>
    data()?.capabilities.find((candidate) => candidate.proto === selectedDevice()?.proto),
  );

  const grouped = createMemo(() => {
    const groups = new Map<
      string,
      { applications: SelfServiceApplication[]; scripts: SelfServiceScript[] }
    >();

    for (const app of data()?.applications ?? []) {
      const group = groups.get(app.category) ?? { applications: [], scripts: [] };

      group.applications.push(app);
      groups.set(app.category, group);
    }

    for (const script of data()?.scripts ?? []) {
      const group = groups.get(script.category) ?? { applications: [], scripts: [] };

      group.scripts.push(script);
      groups.set(script.category, group);
    }

    return [...groups.entries()].sort(([left], [right]) => left.localeCompare(right));
  });

  const installedOnSelected = (app: SelfServiceApplication) =>
    selectedDevice() ? app.installedDeviceIds.includes(selectedDevice()!.id) : false;
  const pendingOnSelected = (app: SelfServiceApplication) =>
    selectedDevice() ? app.pendingDeviceIds.includes(selectedDevice()!.id) : false;
  const appEligible = (app: SelfServiceApplication) =>
    selectedDevice() ? app.eligibleDeviceIds.includes(selectedDevice()!.id) : false;
  const scriptEligible = (script: SelfServiceScript) =>
    selectedDevice() ? script.eligibleDeviceIds.includes(selectedDevice()!.id) : false;

  const runAction = async (key: string, action: () => Promise<{ queued: number }>) => {
    setPending(key);
    setNotice(null);

    try {
      const result = await action();

      setNotice({
        kind: "success",
        text:
          result.queued > 0
            ? "Queued. Your device checks in shortly and the result appears on its timeline."
            : "Nothing was queued for this device right now.",
      });
      void refetch();
    } catch (error) {
      if (error instanceof ApprovalRequiredError) {
        setApproval({ requestId: error.requestId, status: error.status });
        setNotice({
          kind: "error",
          text:
            error.status === "approved"
              ? "An administrator approved this action. Retry it below."
              : "Waiting for an administrator to approve this action.",
        });

        return;
      }

      setNotice({ kind: "error", text: errorMessage(raisedFailure(error)) });
    } finally {
      setPending(null);
    }
  };

  const retryApproval = async () => {
    const current = approval();

    if (!current) return;

    // The retry closure lives in this page session. After a reload the person
    // can re-run the action; an approved request is reused by the API.
    const retry = approvalRetryFor(current.requestId);

    if (!retry) {
      setNotice({
        kind: "error",
        text: "Reload this page and run the action again; the approved request will be reused.",
      });

      return;
    }

    setPending(`approval:${current.requestId}`);

    try {
      await retry.retry({ approvalId: current.requestId });
      setApproval(null);
      setNotice({
        kind: "success",
        text: "Queued. The result appears on your device timeline when it finishes.",
      });
      void refetch();
    } catch (error) {
      if (error instanceof ApprovalRequiredError) {
        setApproval({ requestId: error.requestId, status: error.status });
        setNotice({ kind: "error", text: "Still waiting for approval." });
      } else {
        setNotice({ kind: "error", text: errorMessage(raisedFailure(error)) });
      }
    } finally {
      setPending(null);
    }
  };

  const copy = () => selfServiceEntryCopy(data()?.state ?? "unavailable");

  return (
    <main class="min-h-svh bg-background font-sans text-foreground">
      <Title>{data()?.tenantName ? `Self Service · ${data()!.tenantName}` : "Self Service"}</Title>
      <div class="mx-auto flex w-full max-w-4xl flex-col gap-6 px-4 py-10 sm:px-6">
        <header class="flex flex-col gap-1">
          <p class="text-xs font-medium uppercase tracking-wide text-muted-foreground">
            {data()?.tenantName ?? "Self Service"}
          </p>
          <h1 class="text-2xl font-semibold tracking-tight">{copy().title}</h1>
          <p class="max-w-2xl text-sm leading-relaxed text-muted-foreground">
            {copy().description}
          </p>
        </header>

        <Show
          when={!props.session().isPending}
          fallback={<LoadingState label="Checking your session…" pattern="wave" />}
        >
          <Show
            when={signedIn()}
            fallback={
              <section class="rounded-xl border border-border bg-surface p-6">
                <h2 class="text-sm font-semibold">Sign in to continue</h2>
                <p class="mt-1 text-sm text-muted-foreground">
                  Use the passkey on this device or your organisation's single sign-on.
                </p>
                <a
                  class="mt-4 inline-flex h-9 items-center rounded-lg bg-primary px-3 text-sm font-medium text-primary-foreground"
                  href={selfServiceSignInHref(tenantSlug())}
                >
                  Sign in
                </a>
              </section>
            }
          >
            <Show
              when={!entry.isPending}
              fallback={<LoadingState label="Loading your Self Service…" pattern="wave" />}
            >
              <Show
                when={!entry.isError}
                fallback={
                  <section class="rounded-xl border border-border bg-surface p-6">
                    <h2 class="text-sm font-semibold">Self Service could not load</h2>
                    <p class="mt-1 text-sm text-muted-foreground">{errorMessage(raisedFailure(entry.error))}</p>
                    <Button class="mt-4" size="sm" onClick={() => void refetch()}>
                      Try again
                    </Button>
                  </section>
                }
              >
                <Show
                  when={data()?.state === "ok"}
                  fallback={
                    <section class="rounded-xl border border-border bg-surface p-6">
                      <Show
                        when={data()?.state === "not_enabled"}
                        fallback={<ShieldCheck class="size-5" />}
                      >
                        <Sparkles class="size-5" />
                      </Show>
                      <Show when={data()?.settings.supportUrl}>
                        {(support) => (
                          <p class="mt-4 text-sm">
                            Need help?{" "}
                            <a class="text-primary hover:underline" href={support()}>
                              Contact your administrator
                            </a>
                            .
                          </p>
                        )}
                      </Show>
                    </section>
                  }
                >
                  <Show
                    when={devices().length > 0}
                    fallback={
                      <section class="rounded-xl border border-border bg-surface p-6">
                        <MonitorSmartphone class="size-5" />
                        <h2 class="mt-3 text-sm font-semibold">No devices linked to you</h2>
                        <p class="mt-1 text-sm text-muted-foreground">
                          Your Mattrax account is not linked to a managed device yet. Once your
                          administrator links one, approved software and actions appear here.
                        </p>
                      </section>
                    }
                  >
                    <section class="rounded-xl border border-border bg-surface p-4">
                      <label class="flex flex-col gap-1 text-xs font-medium text-muted-foreground">
                        Apply actions to
                        <select
                          class="h-9 w-full rounded-lg border border-border bg-background px-2 text-sm text-foreground sm:w-72"
                          value={selectedDevice()?.id ?? ""}
                          onChange={(event) => setDeviceId(event.currentTarget.value)}
                        >
                          <For each={devices()}>
                            {(device) => (
                              <option value={device.id}>
                                {device.name} · {selfServicePlatformLabel(device.proto)}
                                {device.status === "enrolled" ? "" : " (not enrolled)"}
                              </option>
                            )}
                          </For>
                        </select>
                      </label>
                      <Show when={selectedDevice()}>
                        {(device) => (
                          <div class="mt-3 flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
                            <Badge variant={device().status === "enrolled" ? "success" : "outline"}>
                              {device().status}
                            </Badge>
                            <span>Last seen {new Date(device().lastSeenAt).toLocaleString()}</span>
                          </div>
                        )}
                      </Show>
                      <Show when={capability()?.note}>
                        {(note) => (
                          <p class="mt-3 rounded-lg border border-border bg-background px-3 py-2 text-xs leading-relaxed text-muted-foreground">
                            {note()}
                          </p>
                        )}
                      </Show>
                      <Show when={data()?.settings.intro}>
                        {(intro) => (
                          <p class="mt-3 text-xs leading-relaxed text-muted-foreground">{intro()}</p>
                        )}
                      </Show>
                    </section>

                    <Show
                      when={grouped().length > 0}
                      fallback={
                        <section class="rounded-xl border border-border bg-surface p-6">
                          <ShieldCheck class="size-5" />
                          <h2 class="mt-3 text-sm font-semibold">Nothing is available yet</h2>
                          <p class="mt-1 text-sm text-muted-foreground">
                            Your administrator has not published any approved software or actions
                            for your devices. Check back later or ask them to add something.
                          </p>
                        </section>
                      }
                    >
                      <For each={grouped()}>
                        {([category, group]) => (
                          <section class="flex flex-col gap-3">
                            <h2 class="text-sm font-semibold text-foreground">{category}</h2>
                            <div class="grid gap-3 md:grid-cols-2">
                              <For each={group.applications}>
                                {(app) => (
                                  <article class="flex flex-col gap-3 rounded-xl border border-border bg-surface p-4">
                                    <div class="flex items-start justify-between gap-3">
                                      <div class="min-w-0">
                                        <h3 class="truncate text-sm font-semibold text-foreground">
                                          {app.name}
                                        </h3>
                                        <p class="mt-1 line-clamp-3 text-xs leading-relaxed text-muted-foreground">
                                          {app.description || "Approved by your administrator."}
                                        </p>
                                      </div>
                                      <Badge variant="outline">
                                        {selfServicePlatformLabel(app.platform)}
                                      </Badge>
                                    </div>
                                    <div class="mt-auto flex flex-wrap items-center gap-2">
                                      <Show when={installedOnSelected(app)}>
                                        <Badge variant="success">Installed</Badge>
                                      </Show>
                                      <Show when={!installedOnSelected(app) && pendingOnSelected(app)}>
                                        <Badge variant="outline">Installation pending</Badge>
                                      </Show>
                                      <Button
                                        size="sm"
                                        variant={installedOnSelected(app) ? "outline" : undefined}
                                        disabled={
                                          !appEligible(app) ||
                                          pendingOnSelected(app) ||
                                          pending() !== null
                                        }
                                        onClick={() => {
                                          const device = selectedDevice();

                                          if (!device) return;

                                          void runAction(`app:${app.id}`, () =>
                                            enterprise.installSelfServiceEntryApplication(
                                              tenantSlug(),
                                              app.id,
                                              device.id,
                                            ),
                                          );
                                        }}
                                      >
                                        {installedOnSelected(app)
                                          ? "Reinstall"
                                          : pendingOnSelected(app)
                                            ? "Queued"
                                            : "Install"}
                                      </Button>
                                      <Show when={!appEligible(app) && app.unavailableReason}>
                                        {(reason) => (
                                          <span class="text-xs text-muted-foreground">{reason()}</span>
                                        )}
                                      </Show>
                                    </div>
                                  </article>
                                )}
                              </For>

                              <For each={group.scripts}>
                                {(script) => (
                                  <article class="flex flex-col gap-3 rounded-xl border border-border bg-surface p-4">
                                    <div class="flex items-start justify-between gap-3">
                                      <div class="min-w-0">
                                        <h3 class="truncate text-sm font-semibold text-foreground">
                                          {script.name}
                                        </h3>
                                        <p class="mt-1 line-clamp-3 text-xs leading-relaxed text-muted-foreground">
                                          {script.description ||
                                            "An approved repair or setup action."}
                                        </p>
                                      </div>
                                      <CommandIcon class="size-4 shrink-0" />
                                    </div>
                                    <div class="mt-auto flex flex-wrap items-center gap-2">
                                      <Button
                                        size="sm"
                                        variant="outline"
                                        disabled={!scriptEligible(script) || pending() !== null}
                                        onClick={() => {
                                          const device = selectedDevice();

                                          if (!device) return;

                                          void runAction(`script:${script.id}`, () =>
                                            enterprise.runSelfServiceEntryScript(
                                              tenantSlug(),
                                              script.id,
                                              device.id,
                                            ),
                                          );
                                        }}
                                      >
                                        Run
                                      </Button>
                                      <Show
                                        when={script.lastRuns.find(
                                          (candidate) => candidate.deviceId === selectedDevice()?.id,
                                        )}
                                      >
                                        {(last) => (
                                          <span
                                            class={cn(
                                              "text-xs",
                                              last().status === "failed"
                                                ? "text-destructive"
                                                : "text-muted-foreground",
                                            )}
                                          >
                                            Last run: {last().status}
                                          </span>
                                        )}
                                      </Show>
                                      <Show when={!scriptEligible(script) && script.unavailableReason}>
                                        {(reason) => (
                                          <span class="text-xs text-muted-foreground">{reason()}</span>
                                        )}
                                      </Show>
                                    </div>
                                  </article>
                                )}
                              </For>
                            </div>
                          </section>
                        )}
                      </For>
                    </Show>

                    <Show when={approval()}>
                      {(request) => (
                        <section class="rounded-xl border border-border bg-surface p-4">
                          <h2 class="text-sm font-semibold">Waiting for approval</h2>
                          <p class="mt-1 text-xs leading-relaxed text-muted-foreground">
                            An administrator must approve this action in Settings → Approvals.
                            Request{" "}
                            <code class="font-mono text-foreground">{request().requestId}</code>.
                          </p>
                          <Show when={approvalStatus.data}>
                            {(status) => (
                              <p class="mt-2 text-xs text-muted-foreground" role="status">
                                Status: <span class="text-foreground">{status().status}</span>
                                {status().status === "pending"
                                  ? ` (${status().approvalsReceived} of ${status().approvalsRequired})`
                                  : ""}
                              </p>
                            )}
                          </Show>
                          <Show when={approvalStatus.data?.canRetry || request().status === "approved"}>
                            <Button
                              class="mt-3"
                              size="sm"
                              disabled={pending() !== null}
                              onClick={() => void retryApproval()}
                            >
                              Retry approved action
                            </Button>
                          </Show>
                        </section>
                      )}
                    </Show>

                    <Show when={notice()}>
                      {(message) => (
                        <p
                          class={cn(
                            "rounded-lg border px-3 py-2 text-xs",
                            message().kind === "error"
                              ? "border-destructive/30 text-destructive"
                              : "border-border text-muted-foreground",
                          )}
                          role="status"
                        >
                          {message().text}
                        </p>
                      )}
                    </Show>

                    <Show when={(data()?.settings.links.length ?? 0) > 0}>
                      <section class="rounded-xl border border-border bg-surface p-4">
                        <h2 class="text-sm font-semibold">Help and links</h2>
                        <ul class="mt-2 flex flex-col gap-2">
                          <For each={data()?.settings.links ?? []}>
                            {(link) => (
                              <li>
                                <a
                                  class="text-sm font-medium text-primary hover:underline"
                                  href={link.url}
                                  target="_blank"
                                  rel="noopener noreferrer"
                                >
                                  {link.label}
                                </a>
                                <Show when={link.description}>
                                  <p class="text-xs text-muted-foreground">{link.description}</p>
                                </Show>
                              </li>
                            )}
                          </For>
                        </ul>
                      </section>
                    </Show>

                    <Show when={data()?.settings.supportUrl}>
                      {(support) => (
                        <p class="text-xs text-muted-foreground">
                          Need help?{" "}
                          <a class="text-primary hover:underline" href={support()}>
                            Contact your administrator
                          </a>
                          .
                        </p>
                      )}
                    </Show>
                  </Show>
                </Show>
              </Show>
            </Show>
          </Show>
        </Show>
      </div>
    </main>
  );
}
