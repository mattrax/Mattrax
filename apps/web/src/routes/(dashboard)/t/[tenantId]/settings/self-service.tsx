import { useParams } from "@solidjs/router";
import { useMutation, useQuery, useQueryClient } from "@tanstack/solid-query";
import { createEffect, createSignal, For, Show } from "solid-js";
import { Button, Checkbox, Input, Textarea } from "@mattrax/ui";
import { EmptyState, ErrorText, Panel, PageSkeleton, QueryError } from "~/components/mdm/common";
import { Plus, X } from "~/components/ui/app-icons";
import { toast, toastFailure } from "~/components/toast";
import { enterprise } from "~/lib/enterprise/clients";
import { enterpriseKeys } from "~/lib/enterprise/keys";
import { enterpriseQueries } from "~/lib/enterprise/queries";
import type { SelfServiceAdminItem, SelfServiceLink } from "@mattrax/enterprise-domain/client";
import { useCan } from "~/lib/permissions";
import { selfServiceEntryPath } from "~/lib/self-service-entry";

const linkId = () =>
  typeof crypto.randomUUID === "function" ? crypto.randomUUID() : `link-${Date.now()}`;

export default function SelfServiceSettingsPage() {
  const params = useParams();
  const qc = useQueryClient();
  const { can } = useCan();
  const writable = () => can("self_service.write");
  const admin = useQuery(() => enterpriseQueries.selfServiceAdmin(params.tenantId));
  // The settings layout already cached the tenant; this reads its slug so an
  // administrator can copy the published portal address.
  const tenant = useQuery(() => enterpriseQueries.tenant(params.tenantId));
  const portalPath = () => (tenant.data ? selfServiceEntryPath(tenant.data.slug) : undefined);

  const [enabled, setEnabled] = createSignal(false);
  const [intro, setIntro] = createSignal("");
  const [supportUrl, setSupportUrl] = createSignal("");
  const [links, setLinks] = createSignal<SelfServiceLink[]>([]);

  // Seed the editable draft from the server response. The mutation returns the
  // new settings, so a save re-seeds through the same path.
  createEffect(
    () => admin.data?.settings,
    (settings) => {
      if (!settings) return;

      setEnabled(settings.enabled);
      setIntro(settings.intro ?? "");
      setSupportUrl(settings.supportUrl ?? "");
      setLinks(settings.links.map((link) => ({ ...link })));
    },
  );

  const invalidate = () =>
    Promise.all([
      qc.invalidateQueries({ queryKey: enterpriseKeys.selfServiceAdmin(params.tenantId) }),
      qc.invalidateQueries({ queryKey: enterpriseKeys.selfServicePortal(params.tenantId) }),
    ]);

  const saveSettings = useMutation(() => ({
    mutationFn: () =>
      enterprise.patchSelfServiceSettings(params.tenantId, {
        enabled: enabled(),
        intro: intro().trim() || null,
        supportUrl: supportUrl().trim() || null,
        links: links()
          .map((link) => ({
            id: link.id,
            label: link.label.trim(),
            url: link.url.trim(),
            description: link.description?.trim() || null,
          }))
          .filter((link) => link.label && link.url),
      }),
    onSuccess: () => toast.success("Self Service settings saved"),
    onError: (error) =>
      toastFailure("Could not save Self Service settings", error, "Check the fields and retry."),
    onSettled: () => void invalidate(),
  }));

  const publish = useMutation(() => ({
    mutationFn: (input: {
      item: SelfServiceAdminItem;
      selfService: boolean;
      category?: string | null;
    }) =>
      input.item.kind === "application"
        ? enterprise.patchSelfServiceApplication(params.tenantId, input.item.id, {
            selfService: input.selfService,
            category: input.category ?? input.item.category,
          })
        : enterprise.patchSelfServiceScript(params.tenantId, input.item.id, {
            selfService: input.selfService,
            category: input.category ?? input.item.category,
          }),
    onSuccess: (_result, input) =>
      toast.success(input.selfService ? "Published to Self Service" : "Removed from Self Service", {
        description: input.item.name,
      }),
    onError: (error) => toastFailure("Could not update this item", error, "Try again in a moment."),
    onSettled: () => void invalidate(),
  }));

  const items = () => admin.data?.items ?? [];
  const applications = () => items().filter((item) => item.kind === "application");
  const scripts = () => items().filter((item) => item.kind === "script");

  return (
    <Show
      when={writable()}
      fallback={
        <p class="text-sm text-muted-foreground">
          You do not have permission to configure Self Service.
        </p>
      }
    >
      <div class="flex max-w-3xl flex-col gap-5">
        <Show when={!admin.isPending} fallback={<PageSkeleton rows={5} />}>
          <Show
            when={!admin.isError}
            fallback={<QueryError error={admin.error} onRetry={() => void admin.refetch()} />}
          >
            <Panel
              title="Portal"
              description="Self Service is a signed-in end-user page at /self-service/<tenant-slug>. Directory people do not need tenant membership to use it. Turning it off hides every item and rejects actions; nothing is unassigned."
            >
              <div class="flex flex-col gap-4">
                <Show when={portalPath()}>
                  {(path) => (
                    <p class="rounded-lg border border-border bg-surface px-3 py-2 text-xs text-muted-foreground">
                      Portal address{" "}
                      <code class="font-mono text-foreground">{path()}</code>
                    </p>
                  )}
                </Show>
                <label class="flex items-start gap-3 text-sm">
                  <Checkbox
                    checked={enabled()}
                    onCheckedChange={(checked) => setEnabled(checked === true)}
                  />
                  <span>
                    <span class="font-medium text-foreground">Enable Self Service</span>
                    <span class="mt-0.5 block text-xs text-muted-foreground">
                      Directory people can open the portal. Only items published below are visible.
                    </span>
                  </span>
                </label>

                <label class="flex flex-col gap-1.5 text-xs font-medium text-muted-foreground">
                  Introduction
                  <Textarea
                    rows={3}
                    value={intro()}
                    placeholder="What this portal is for, and what to do when something is missing."
                    onInput={(event) => setIntro(event.currentTarget.value)}
                  />
                </label>

                <label class="flex flex-col gap-1.5 text-xs font-medium text-muted-foreground">
                  Support link
                  <Input
                    value={supportUrl()}
                    placeholder="https://intranet.example.com/it-help or mailto:it@example.com"
                    onInput={(event) => setSupportUrl(event.currentTarget.value)}
                  />
                  <span class="font-normal text-muted-foreground">
                    Shown as "Contact your administrator". Leave blank to hide it.
                  </span>
                </label>

                <div class="flex flex-col gap-2">
                  <div class="flex items-center justify-between">
                    <span class="text-xs font-medium text-muted-foreground">Bookmarks</span>
                    <Button
                      type="button"
                      size="sm"
                      variant="outline"
                      onClick={() =>
                        setLinks((current) => [
                          ...current,
                          { id: linkId(), label: "", url: "", description: null },
                        ])
                      }
                    >
                      <Plus class="size-3.5" /> Add link
                    </Button>
                  </div>
                  <Show
                    when={links().length > 0}
                    fallback={
                      <p class="text-xs text-muted-foreground">
                        Add links to the intranet, a VPN guide or the service desk.
                      </p>
                    }
                  >
                    <div class="flex flex-col gap-2">
                      <For each={links()}>
                        {(link, index) => (
                          <div class="grid gap-2 rounded-lg border border-border bg-surface p-2 sm:grid-cols-3">
                            <Input
                              value={link.label}
                              placeholder="Label"
                              aria-label="Bookmark label"
                              onInput={(event) =>
                                setLinks((current) =>
                                  current.map((entry, entryIndex) =>
                                    entryIndex === index()
                                      ? { ...entry, label: event.currentTarget.value }
                                      : entry,
                                  ),
                                )
                              }
                            />
                            <Input
                              value={link.url}
                              placeholder="https://..."
                              aria-label="Bookmark URL"
                              onInput={(event) =>
                                setLinks((current) =>
                                  current.map((entry, entryIndex) =>
                                    entryIndex === index()
                                      ? { ...entry, url: event.currentTarget.value }
                                      : entry,
                                  ),
                                )
                              }
                            />
                            <Button
                              type="button"
                              size="icon"
                              variant="ghost"
                              aria-label={`Remove ${link.label || "bookmark"}`}
                              onClick={() =>
                                setLinks((current) =>
                                  current.filter((_entry, entryIndex) => entryIndex !== index()),
                                )
                              }
                            >
                              <X class="size-3.5" />
                            </Button>
                          </div>
                        )}
                      </For>
                    </div>
                  </Show>
                </div>

                <Show when={saveSettings.isError}>
                  <ErrorText error={saveSettings.error} />
                </Show>

                <div class="flex justify-end">
                  <Button
                    disabled={!writable() || saveSettings.isPending}
                    onClick={() => saveSettings.mutate()}
                  >
                    Save settings
                  </Button>
                </div>
              </div>
            </Panel>

            <Show
              when={items().length > 0}
              fallback={
                <Panel>
                  <EmptyState
                    title="No catalogue items yet"
                    description="Create an application or script first, assign it to a group or device, then publish it here."
                  />
                </Panel>
              }
            >
              <For
                each={[
                  { label: "Applications", items: applications() },
                  { label: "Scripts", items: scripts() },
                ]}
              >
                {({ label, items: rows }) => (
                  <Show when={rows.length > 0}>
                    <Panel
                      title={label}
                      description="Publishing only exposes the item to members whose own device is already in its assignments."
                    >
                      <div class="flex flex-col divide-y divide-border">
                        <For each={rows}>
                          {(item) => (
                            <div class="flex flex-col gap-2 py-3 first:pt-0 last:pb-0 sm:flex-row sm:items-center sm:justify-between">
                              <label class="flex min-w-0 items-start gap-3">
                                <Checkbox
                                  class="mt-0.5"
                                  checked={item.selfService}
                                  disabled={!writable() || publish.isPending}
                                  onCheckedChange={(checked) =>
                                    publish.mutate({
                                      item,
                                      selfService: checked === true,
                                    })
                                  }
                                />
                                <span class="min-w-0">
                                  <span class="block truncate text-sm font-medium text-foreground">
                                    {item.name}
                                  </span>
                                  <span class="mt-0.5 block text-xs text-muted-foreground">
                                    {item.platform ? `${item.platform} · ` : ""}
                                    {item.assignedDeviceCount} assigned device
                                    {item.assignedDeviceCount === 1 ? "" : "s"}
                                    <Show when={item.reason}>
                                      {" · "}
                                      <span class="text-muted-foreground">{item.reason}</span>
                                    </Show>
                                  </span>
                                </span>
                              </label>
                              <div class="flex items-center gap-2 sm:shrink-0">
                                <Input
                                  class="h-8 w-40"
                                  value={item.category ?? ""}
                                  placeholder="Category"
                                  aria-label={`Category for ${item.name}`}
                                  disabled={!writable() || publish.isPending}
                                  onChange={(event) =>
                                    publish.mutate({
                                      item,
                                      selfService: item.selfService,
                                      category: event.currentTarget.value.trim() || null,
                                    })
                                  }
                                />
                              </div>
                            </div>
                          )}
                        </For>
                      </div>
                    </Panel>
                  </Show>
                )}
              </For>
            </Show>
          </Show>
        </Show>
      </div>
    </Show>
  );
}
