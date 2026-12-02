import { useParams } from "@solidjs/router";
import type { RoutePreloadFuncArgs } from "@solidjs/router";
import { useQuery } from "@tanstack/solid-query";
import { createMemo, For, Show } from "solid-js";
import { Badge } from "@mattrax/ui";
import { EmptyState, Page, PageHeader, Panel, QueryError } from "~/components/mdm/common";
import ApplicationViewTabs from "~/components/mdm/application-view-tabs";
import { enterpriseQueries } from "~/lib/enterprise/queries";
import { sortVppFleetAssets } from "~/lib/vpp-fleet";
import { preloadPageWithPermissions } from "~/lib/route-preload";
import { queryClient } from "~/lib/query-client";
import { routes } from "~/lib/routes";

export const route = {
  preload: (args: RoutePreloadFuncArgs) =>
    preloadPageWithPermissions(args, [
      {
        permission: "management.read",
        load: () =>
          Promise.all([
            queryClient.ensureQueryData(enterpriseQueries.vpp(args.params.tenantId!)),
            queryClient.ensureQueryData(enterpriseQueries.vppFleet(args.params.tenantId!)),
          ]),
      },
    ]),
};

/**
 * Fleet view of Apps & Books seats.
 *
 * Apple reports its own pool; the local assignment rows name who actually holds
 * a seat. Showing both is what makes an over-allocation visible instead of
 * hiding it behind a clamped availability count.
 */
export default function VppFleetPage() {
  const params = useParams();
  const vpp = useQuery(() => enterpriseQueries.vpp(params.tenantId));
  const fleet = useQuery(() => enterpriseQueries.vppFleet(params.tenantId));

  const rows = createMemo(() => sortVppFleetAssets(fleet.data?.assets ?? []));

  const totals = createMemo(() => ({
    total: fleet.data?.totalLicenses ?? 0,
    assigned: fleet.data?.assignedSeats ?? 0,
    available: fleet.data?.availableSeats ?? 0,
    over: fleet.data?.overAllocatedSeats ?? 0,
  }));

  return (
    <Page>
      <PageHeader
        title="Apps & Books"
        description="Licence pools, the people holding seats, and any over-allocation."
      />
      <ApplicationViewTabs tenantId={params.tenantId!} active="vpp" />

      <QueryError error={vpp.error} onRetry={() => void vpp.refetch()} />
      <QueryError error={fleet.error} onRetry={() => void fleet.refetch()} />

      <Show
        when={vpp.data?.configured}
        fallback={
          <Panel
            title="Apps & Books is not connected"
            description="Upload an Apps and Books location token before assigning user licences."
          >
            <p class="text-xs leading-relaxed text-muted-foreground">
              An operator can connect the token under{" "}
              <a class="underline" href={routes.tenant(params.tenantId).settingsTab("management")}>
                Settings → Management
              </a>
              . User licences follow the person's Apple Account and fall back to their directory
              email when no explicit account is set.
            </p>
          </Panel>
        }
      >
        <Panel
          title="Seat summary"
          description={
            fleet.data?.location
              ? `Location ${fleet.data.location}`
              : "The Apps & Books location token"
          }
        >
          <div class="grid grid-cols-2 gap-3 sm:grid-cols-4">
            <For
              each={[
                { label: "Purchased", value: totals().total },
                { label: "Assigned", value: totals().assigned },
                { label: "Available", value: totals().available },
                { label: "Over-allocated", value: totals().over },
              ]}
            >
              {(item) => (
                <div class="rounded-lg border border-border bg-surface p-3">
                  <p class="text-xs font-medium text-muted-foreground">{item.label}</p>
                  <p
                    class={
                      item.label === "Over-allocated" && item.value > 0
                        ? "mt-1 text-xl font-semibold tabular-nums text-warning-foreground"
                        : "mt-1 text-xl font-semibold tabular-nums text-foreground"
                    }
                  >
                    {item.value}
                  </p>
                </div>
              )}
            </For>
          </div>
          <Show when={totals().over > 0}>
            <p
              role="alert"
              class="mt-3 rounded-lg border border-warning/25 bg-warning/[0.07] p-3 text-xs leading-relaxed text-warning-foreground"
            >
              This tenant holds more seats than it purchased. Sync Apps & Books and release a seat
              below, or purchase more licences in Apple Business Manager, before another assignment.
            </p>
          </Show>
          <p class="mt-3 text-xs leading-relaxed text-muted-foreground">
            A pending user association already reserves a seat. Disabled people and people removed
            from every granting directory group are released automatically by the scheduled Apps &
            Books sync.
          </p>
        </Panel>

        <Show
          when={rows().length > 0}
          fallback={
            <Panel>
              <EmptyState
                title="No licence pools"
                description="Sync Apps & Books from Settings → Management to load the purchased licences."
              />
            </Panel>
          }
        >
          <div class="space-y-3">
            <For each={rows()}>
              {(asset) => {
                const assetHolders = () => asset.users;
                const over = () => asset.overAllocatedSeats;

                return (
                  <Panel
                    title={asset.name}
                    description={`App Store ID ${asset.adamId}${asset.bundleId ? ` · ${asset.bundleId}` : ""}`}
                  >
                    <div class="flex flex-wrap items-center gap-1.5">
                      <Show when={!asset.deviceAssignable}>
                        <Badge variant="outline">User-only licence</Badge>
                      </Show>
                      <Show when={over() > 0}>
                        <Badge variant="destructive">{over()} over-allocated</Badge>
                      </Show>
                    </div>
                    <p class="mt-2 text-xs text-muted-foreground">
                      {asset.unlimited ? "Unlimited" : asset.totalLicenses} purchased ·{" "}
                      {asset.assignedSeats} assigned ·{" "}
                      {asset.unlimited ? "Unlimited" : asset.availableSeats} available
                      <Show when={asset.retiredLicenses > 0}>
                        {" "}· {asset.retiredLicenses} retired
                      </Show>
                    </p>
                    <Show when={over() > 0}>
                      <p
                        role="alert"
                        class="mt-2 rounded-md border border-warning/25 bg-warning/[0.07] p-2 text-xs leading-relaxed text-warning-foreground"
                      >
                        Assignments exceed purchased seats by {over()}. Apple may still report the
                        old pool until the next sync; release a seat or buy more licences.
                      </p>
                    </Show>
                    <Show
                      when={assetHolders().length > 0}
                      fallback={
                        <p class="mt-3 text-xs text-muted-foreground">
                          No directory person holds a seat for this app.
                        </p>
                      }
                    >
                      <p class="mt-3 text-xs text-muted-foreground">
                        {asset.userCount} holder{asset.userCount === 1 ? "" : "s"}
                        <Show when={asset.usersTruncated}>
                          {" "}· showing the first {assetHolders().length}
                        </Show>
                      </p>
                      <ul class="mt-1 divide-y divide-border rounded-lg border border-border">
                        <For each={assetHolders()}>
                          {(holder) => (
                            <li class="flex flex-wrap items-center gap-x-3 gap-y-1 px-3 py-2">
                              <a
                                class="min-w-0 flex-1 truncate text-xs font-medium text-foreground hover:underline"
                                href={routes.tenant(params.tenantId).user(holder.userId)}
                              >
                                {holder.userName ?? holder.userEmail}
                              </a>
                              <span class="min-w-0 truncate text-xs text-muted-foreground">
                                {holder.clientUserId ?? holder.appleAccount ?? holder.userEmail}
                              </span>
                              <Badge variant={holder.state === "pending" ? "outline" : "secondary"}>
                                {holder.state}
                              </Badge>
                            </li>
                          )}
                        </For>
                      </ul>
                    </Show>
                  </Panel>
                );
              }}
            </For>
          </div>
        </Show>
      </Show>
    </Page>
  );
}
